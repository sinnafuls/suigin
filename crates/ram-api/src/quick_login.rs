//! Quick Log In, approving and adding.

use async_trait::async_trait;
use ram_core::account::Credential;
use ram_core::error::ApiError;
use ram_core::quick_login::{DeviceInfo, LoginOffer, OfferStatus, PendingApproval, QuickLoginCode};
use ram_core::roblox::NewLogin;
use ram_core::secret::SecretString;
use ram_core::traits::QuickLoginApi;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::endpoints as at;
use crate::http::{Actor, Call, Reply, RobloxClient};

/// Used when `expirationTime` cannot be read. Velora's assumption, not a
/// documented lifetime.
const FALLBACK_LIFETIME: time::Duration = time::Duration::minutes(5);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    code: String,
    private_key: String,
    #[serde(default)]
    expiration_time: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Polled {
    status: String,
    account_name: Option<String>,
}

fn says_code_invalid(reply: &Reply) -> bool {
    !reply.is_challenge() && reply.messages().iter().any(|m| m == "CodeInvalid")
}

/// For calls that carry only a code, any 400 means the code is no good.
fn code_rejected(reply: &Reply) -> bool {
    says_code_invalid(reply) || (reply.status == 400 && !reply.is_challenge())
}

/// A timestamp without a timezone is read as UTC (Velora's assumption).
/// When the offer ends, by this PC's clock. Roblox states it by its own.
fn expiry(value: &Value, ahead: time::Duration) -> OffsetDateTime {
    value
        .as_str()
        .and_then(|text| {
            let has_zone = text
                .split_once('T')
                .is_some_and(|(_, time)| time.contains(['Z', 'z', '+', '-']));
            let text = if has_zone {
                text.to_owned()
            } else {
                format!("{text}Z")
            };
            OffsetDateTime::parse(&text, &Rfc3339).ok()
        })
        .map(|at| at.saturating_sub(ahead))
        .unwrap_or_else(|| OffsetDateTime::now_utc() + FALLBACK_LIFETIME)
}

impl RobloxClient {
    async fn send_code(
        &self,
        who: &Credential,
        route: at::Route,
        code: &QuickLoginCode,
    ) -> Result<Reply, ApiError> {
        let mut actor = Actor::of(who);
        let call = Call::new(route)
            .json(json!({ "code": code.expose() }))
            .secret(code.expose());
        let reply = self.send(&mut actor, &call).await?;
        if reply.status.is_success() {
            Ok(reply)
        } else if code_rejected(&reply) {
            Err(ApiError::CodeInvalidOrExpired)
        } else {
            Err(self.failure(&reply, &actor, &call))
        }
    }
}

#[async_trait]
impl QuickLoginApi for RobloxClient {
    async fn look_up(
        &self,
        who: &Credential,
        code: QuickLoginCode,
    ) -> Result<PendingApproval, ApiError> {
        let reply = self.send_code(who, at::LOGIN_ENTER_CODE, &code).await?;
        // The field names are assumed (C# only); either may be missing.
        let info: serde_json::Map<String, Value> = reply.json("login device")?;
        let text = |name| {
            info.get(name)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let device = DeviceInfo {
            device: text("deviceInfo"),
            location: text("location"),
        };
        Ok(PendingApproval::from_lookup(code, device))
    }

    async fn approve(&self, who: &Credential, approval: PendingApproval) -> Result<(), ApiError> {
        let code = approval.into_confirmed_code();
        self.send_code(who, at::LOGIN_VALIDATE_CODE, &code).await?;
        Ok(())
    }

    async fn create_offer(&self) -> Result<LoginOffer, ApiError> {
        let call = Call::new(at::LOGIN_CREATE).json(json!({}));
        let created: Created = self
            .fetch(&mut Actor::anonymous(), call, "login offer")
            .await?;
        let private_key = SecretString::new(created.private_key);
        let code = QuickLoginCode::parse(&created.code).map_err(|_| ApiError::Malformed {
            what: "login offer code",
        })?;
        Ok(LoginOffer {
            code,
            private_key,
            expires_at: expiry(&created.expiration_time, self.server_ahead()),
        })
    }

    async fn poll_offer(&self, offer: &LoginOffer) -> Result<OfferStatus, ApiError> {
        let mut actor = Actor::anonymous();
        let (code, key) = (offer.code.expose(), offer.private_key.expose());
        let call = Call::new(at::LOGIN_STATUS)
            .json(json!({ "code": code, "privateKey": key }))
            .secret(code)
            .secret(key);
        let reply = self.send(&mut actor, &call).await?;
        if !reply.status.is_success() {
            return if code_rejected(&reply) {
                Ok(OfferStatus::Expired)
            } else {
                Err(self.failure(&reply, &actor, &call))
            };
        }
        let polled: Polled = reply.json("login status")?;
        match polled.status.as_str() {
            "Created" => Ok(OfferStatus::Created),
            "UserLinked" => Ok(OfferStatus::UserLinked {
                account_name: polled.account_name.filter(|n| !n.is_empty()),
            }),
            "Validated" => Ok(OfferStatus::Validated),
            "Cancelled" => Ok(OfferStatus::Cancelled),
            "CodeInvalid" | "Expired" => Ok(OfferStatus::Expired),
            _ => Err(ApiError::Malformed {
                what: "login status",
            }),
        }
    }

    async fn cancel_offer(&self, offer: LoginOffer) -> Result<(), ApiError> {
        let code = offer.code.expose();
        let call = Call::new(at::LOGIN_CANCEL)
            .json(json!({ "code": code }))
            .secret(code);
        self.ok(&mut Actor::anonymous(), call).await?;
        Ok(())
    }

    async fn redeem_offer(&self, offer: LoginOffer) -> Result<NewLogin, ApiError> {
        let mut actor = Actor::anonymous();
        let (code, key) = (offer.code.expose(), offer.private_key.expose());
        let call = Call::new(at::LOGIN)
            .json(json!({ "ctype": "AuthToken", "cvalue": code, "password": key }))
            .secret(code)
            .secret(key);
        let reply = self.send(&mut actor, &call).await?;
        if !reply.status.is_success() {
            // Not `code_rejected`: a 400 here may be about something else.
            return Err(if says_code_invalid(&reply) {
                ApiError::CodeInvalidOrExpired
            } else {
                self.failure(&reply, &actor, &call)
            });
        }
        let missing = ApiError::Malformed {
            what: "login cookie",
        };
        if actor.cookie.is_none() {
            return Err(missing);
        }
        // The body of a successful login is undocumented, so ask who we are.
        let user = self.authenticated(&mut actor).await?;
        let cookie = actor.cookie.ok_or(missing)?;
        Ok(NewLogin { user, cookie })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offers_end_is_moved_to_this_pcs_clock() {
        let stated = Value::from("Sun, 1970 is not this");
        let now = OffsetDateTime::now_utc();
        assert!(expiry(&stated, time::Duration::hours(1)) >= now + FALLBACK_LIFETIME);
        let stated = Value::from("2026-12-27T13:05:00Z");
        let local = expiry(&stated, time::Duration::hours(1));
        assert_eq!(local, time::macros::datetime!(2026-12-27 12:05 UTC));
    }

    #[test]
    fn the_date_of_an_http_reply_can_be_read() {
        use time::format_description::well_known::Rfc2822;
        let read = OffsetDateTime::parse("Sun, 27 Dec 2026 12:00:05 GMT", &Rfc2822);
        assert_eq!(read, Ok(time::macros::datetime!(2026-12-27 12:00:05 UTC)));
    }
}
