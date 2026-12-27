//! Changes to an account.

use async_trait::async_trait;
use ram_core::account::{Credential, UserId};
use ram_core::error::ApiError;
use ram_core::roblox::{FollowPrivacy, Outfit, PinState, User, WearResult};
use ram_core::secret::SecretString;
use ram_core::traits::AccountActionsApi;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::endpoints::{self as at, Route};
use crate::http::{Actor, Call, RobloxClient};
use crate::users::Data;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pin {
    is_enabled: bool,
    /// Its meaning is unknown; the C# treats a positive number as unlocked.
    #[serde(default)]
    unlocked_until: Value,
}

impl Pin {
    fn state(&self) -> PinState {
        PinState {
            enabled: self.is_enabled,
            unlocked: !self.is_enabled || self.unlocked_until.as_f64().is_some_and(|n| n > 0.0),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Blocked {
    blocked_users: Vec<BlockedUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlockedUser {
    user_id: u64,
}

#[derive(Deserialize)]
struct WireOutfit {
    id: u64,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Worn {
    #[serde(default)]
    invalid_asset_ids: Vec<u64>,
}

/// A write with the website's headers.
fn from_web<'a>(route: Route) -> Call<'a> {
    Call::new(route)
        .referer(at::WEB_REFERER)
        .origin(at::WEB_ORIGIN)
}

#[async_trait]
impl AccountActionsApi for RobloxClient {
    async fn pin_state(&self, who: &Credential) -> Result<PinState, ApiError> {
        let call = Call::new(at::PIN_STATE).referer(at::WEB_REFERER);
        let pin: Pin = self.fetch(&mut Actor::of(who), call, "PIN state").await?;
        Ok(pin.state())
    }

    async fn unlock_pin(&self, who: &Credential, pin: &SecretString) -> Result<(), ApiError> {
        let pin = pin.expose().as_str();
        if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ApiError::InvalidInput("A PIN has 4 digits."));
        }
        let call = from_web(at::PIN_UNLOCK)
            .form(vec![("pin", pin)])
            .secret(pin);
        let reply: Value = self.fetch(&mut Actor::of(who), call, "PIN unlock").await?;
        // The C# reads `isEnabled` and `unlockedUntil` here too.
        match serde_json::from_value::<Pin>(reply) {
            Ok(pin) if !pin.state().unlocked => Err(ApiError::PinLocked),
            _ => Ok(()),
        }
    }

    async fn change_password(
        &self,
        who: &Credential,
        current: &SecretString,
        new: &SecretString,
    ) -> Result<Option<SecretString>, ApiError> {
        let (current, new) = (current.expose().as_str(), new.expose().as_str());
        if current.is_empty() || new.is_empty() {
            return Err(ApiError::InvalidInput("Enter both passwords."));
        }
        let mut actor = Actor::of(who);
        let call = from_web(at::CHANGE_PASSWORD)
            .form(vec![("currentPassword", current), ("newPassword", new)])
            .secret(current)
            .secret(new);
        self.ok(&mut actor, call).await?;
        Ok(actor.cookie.filter(|_| actor.rotated))
    }

    async fn change_email(
        &self,
        who: &Credential,
        password: &SecretString,
        email: &str,
    ) -> Result<(), ApiError> {
        let password = password.expose().as_str();
        if password.is_empty() || !email.contains('@') {
            return Err(ApiError::InvalidInput(
                "Enter the password and an email address.",
            ));
        }
        let call = from_web(at::CHANGE_EMAIL)
            .form(vec![("password", password), ("emailAddress", email)])
            .secret(password)
            .secret(email);
        self.ok(&mut Actor::of(who), call).await?;
        Ok(())
    }

    async fn set_follow_privacy(
        &self,
        who: &Credential,
        value: FollowPrivacy,
    ) -> Result<(), ApiError> {
        let value = match value {
            FollowPrivacy::Everyone => "All",
            FollowPrivacy::Followers => "Followers",
            FollowPrivacy::Following => "Following",
            FollowPrivacy::Friends => "Friends",
            FollowPrivacy::NoOne => "NoOne",
        };
        let call = Call::new(at::FOLLOW_PRIVACY)
            .referer(at::MY_ACCOUNT_REFERER)
            .origin(at::WEB_ORIGIN)
            .form(vec![("FollowMePrivacy", value)]);
        self.ok(&mut Actor::of(who), call).await?;
        Ok(())
    }

    async fn set_display_name(
        &self,
        who: &Credential,
        user: UserId,
        display_name: &str,
    ) -> Result<(), ApiError> {
        if display_name.trim().is_empty() {
            return Err(ApiError::InvalidInput("Enter a display name."));
        }
        let call = from_web(at::DISPLAY_NAME)
            .id("{userId}", user.0)
            .json(json!({ "newDisplayName": display_name }));
        self.ok(&mut Actor::of(who), call).await?;
        Ok(())
    }

    async fn send_friend_request(&self, who: &Credential, to: UserId) -> Result<(), ApiError> {
        let call = from_web(at::FRIEND_REQUEST)
            .id("{userId}", to.0)
            .json(json!({}));
        self.ok(&mut Actor::of(who), call).await?;
        Ok(())
    }

    async fn set_blocked(
        &self,
        who: &Credential,
        user: UserId,
        blocked: bool,
    ) -> Result<(), ApiError> {
        // Assumed: only the 2024 C# shows these.
        let route = if blocked { at::BLOCK } else { at::UNBLOCK };
        let call = from_web(route).id("{userId}", user.0);
        self.ok(&mut Actor::of(who), call).await?;
        Ok(())
    }

    async fn blocked_users(&self, who: &Credential) -> Result<Vec<User>, ApiError> {
        // Assumed, including that one reply holds the whole list.
        let call = Call::new(at::BLOCKED_USERS);
        let found: Blocked = self
            .fetch(&mut Actor::of(who), call, "blocked list")
            .await?;
        // Only `userId` is evidenced, so names come from the users endpoint.
        let ids: Vec<u64> = found.blocked_users.iter().map(|u| u.user_id).collect();
        let mut named = self.users_by_id(&ids).await?;
        Ok(ids
            .into_iter()
            .map(|id| match named.iter().position(|u| u.id.0 == id) {
                Some(index) => named.swap_remove(index),
                // Kept so that it can still be unblocked.
                None => User {
                    id: UserId(id),
                    name: String::new(),
                    display_name: String::new(),
                },
            })
            .collect())
    }

    async fn outfits(&self, user: UserId) -> Result<Vec<Outfit>, ApiError> {
        // shortcut: the first 50 outfits, as the C#; upgrade when an account
        // with more reports missing ones.
        let call = Call::new(at::OUTFITS)
            .id("{userId}", user.0)
            .query("page", "1")
            .query("itemsPerPage", "50");
        let found: Data<WireOutfit> = self.fetch(&mut Actor::anonymous(), call, "outfits").await?;
        Ok(found
            .data
            .into_iter()
            .map(|o| Outfit {
                id: o.id,
                name: o.name,
            })
            .collect())
    }

    async fn wear_outfit(&self, who: &Credential, outfit: u64) -> Result<WearResult, ApiError> {
        // All assumed: this follows the C# `SetAvatar`, except that a failed
        // step stops the rest instead of being ignored.
        let call = Call::new(at::OUTFIT_DETAILS).id("{outfitId}", outfit);
        let details: Map<String, Value> = self
            .fetch(&mut Actor::anonymous(), call, "outfit details")
            .await?;
        let part = |name: &str| details.get(name).filter(|v| !v.is_null());
        let steps = [
            (
                at::SET_AVATAR_TYPE,
                part("playerAvatarType").map(|v| json!({ "playerAvatarType": v })),
            ),
            (
                at::SET_SCALES,
                part("scales").or_else(|| part("scale")).cloned(),
            ),
            (at::SET_BODY_COLORS, part("bodyColors").cloned()),
        ];
        let assets = part("assets").map(|v| json!({ "assets": v }));
        if assets.is_none() && steps.iter().all(|(_, body)| body.is_none()) {
            return Err(ApiError::Malformed {
                what: "outfit details",
            });
        }
        let mut actor = Actor::of(who);
        for (route, body) in steps {
            if let Some(body) = body {
                self.ok(&mut actor, from_web(route).json(body)).await?;
            }
        }
        let mut missing_assets = Vec::new();
        if let Some(body) = assets {
            let call = from_web(at::SET_WEARING).json(body);
            let worn: Worn = self.fetch(&mut actor, call, "worn assets").await?;
            missing_assets = worn.invalid_asset_ids;
        }
        Ok(WearResult { missing_assets })
    }
}
