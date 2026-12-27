//! Users, presence and thumbnails.

use std::collections::HashSet;

use async_trait::async_trait;
use ram_core::account::{Credential, JobId, PlaceId, UniverseId, UserId};
use ram_core::error::ApiError;
use ram_core::roblox::{Presence, PresenceKind, User};
use ram_core::traits::UsersApi;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::WireUser;
use crate::endpoints as at;
use crate::http::{Actor, Call, RobloxClient};

const PRESENCE_BATCH: usize = 50;
const USER_BATCH: usize = 100;
/// Headshots are compared by URL, so both sides must ask for the same image.
pub(crate) const HEADSHOT_SIZE: &str = "48x48";

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    pub data: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Thumbnail {
    pub state: Option<String>,
    pub image_url: Option<String>,
}

impl Thumbnail {
    /// The image, once Roblox has rendered it.
    pub(crate) fn url(self) -> Option<String> {
        let done = self.state.is_none_or(|s| s == "Completed");
        self.image_url.filter(|url| done && !url.is_empty())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Presences {
    user_presences: Vec<WirePresence>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePresence {
    user_presence_type: u8,
    user_id: u64,
    last_location: Option<String>,
    place_id: Option<u64>,
    universe_id: Option<u64>,
    game_id: Option<String>,
}

impl From<WirePresence> for Presence {
    fn from(wire: WirePresence) -> Self {
        Self {
            user: UserId(wire.user_id),
            // The numbers are those of the C# enum; others count as offline.
            kind: match wire.user_presence_type {
                1 => PresenceKind::Online,
                2 => PresenceKind::InGame,
                3 => PresenceKind::InStudio,
                _ => PresenceKind::Offline,
            },
            place: wire.place_id.map(PlaceId),
            universe: wire.universe_id.map(UniverseId),
            job: wire
                .game_id
                .and_then(|id| Uuid::parse_str(&id).ok())
                .map(JobId),
            last_location: wire.last_location.filter(|s| !s.is_empty()),
        }
    }
}

impl RobloxClient {
    /// The users with these IDs that Roblox knows.
    pub(crate) async fn users_by_id(&self, ids: &[u64]) -> Result<Vec<User>, ApiError> {
        let mut out = Vec::new();
        for batch in ids.chunks(USER_BATCH) {
            let call = Call::new(at::USERS_BY_ID).json(json!({ "userIds": batch }));
            let found: Data<WireUser> = self.fetch(&mut Actor::anonymous(), call, "users").await?;
            out.extend(found.data.into_iter().map(User::from));
        }
        Ok(out)
    }
}

#[async_trait]
impl UsersApi for RobloxClient {
    async fn find_user(&self, name: &str) -> Result<User, ApiError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ApiError::InvalidInput("Enter a username."));
        }
        let call = Call::new(at::USERNAMES).json(json!({ "usernames": [name] }));
        let found: Data<WireUser> = self.fetch(&mut Actor::anonymous(), call, "user").await?;
        found
            .data
            .into_iter()
            .next()
            .map(User::from)
            .ok_or(ApiError::NotFound)
    }

    async fn presence(
        &self,
        who: Option<&Credential>,
        users: &[UserId],
    ) -> Result<Vec<Presence>, ApiError> {
        let mut seen = HashSet::new();
        let ids: Vec<u64> = users
            .iter()
            .filter(|u| seen.insert(**u))
            .map(|u| u.0)
            .collect();
        let mut actor = Actor::maybe(who);
        let mut out = Vec::new();
        for batch in ids.chunks(PRESENCE_BATCH) {
            let call = Call::new(at::PRESENCE).json(json!({ "userIds": batch }));
            let found: Presences = self.fetch(&mut actor, call, "presence").await?;
            out.extend(found.user_presences.into_iter().map(Presence::from));
        }
        Ok(out)
    }

    async fn headshot_url(&self, user: UserId) -> Result<Option<String>, ApiError> {
        let call = Call::new(at::HEADSHOTS)
            .query("userIds", user.to_string())
            .query("size", HEADSHOT_SIZE)
            .query("format", "Png");
        let found: Data<Thumbnail> = self
            .fetch(&mut Actor::anonymous(), call, "headshot")
            .await?;
        Ok(found.data.into_iter().next().and_then(Thumbnail::url))
    }
}
