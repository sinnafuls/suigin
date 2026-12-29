//! Users, presence and thumbnails.

use std::collections::HashSet;

use async_trait::async_trait;
use ram_core::account::{Credential, JobId, PlaceId, UniverseId, UserId};
use ram_core::error::ApiError;
use ram_core::roblox::{Picture, Presence, PresenceKind, User};
use ram_core::traits::UsersApi;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::WireUser;
use crate::endpoints::{self as at, Route};
use crate::http::{Actor, Call, RobloxClient};

const PRESENCE_BATCH: usize = 50;
const USER_BATCH: usize = 100;
const PICTURE_BATCH: usize = 100;
/// Headshots are compared by URL, so both sides must ask for the same image.
pub(crate) const HEADSHOT_SIZE: &str = "48x48";

#[derive(Deserialize)]
pub(crate) struct Data<T> {
    pub data: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Thumbnail {
    pub target_id: Option<u64>,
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

impl RobloxClient {
    async fn thumbnails(
        &self,
        route: Route,
        list: &'static str,
        mut ids: Vec<u64>,
        picture: impl Fn(u64) -> Picture,
    ) -> Result<Vec<(Picture, String)>, ApiError> {
        ids.sort_unstable();
        ids.dedup();
        let mut out = Vec::new();
        for batch in ids.chunks(PICTURE_BATCH) {
            let joined: Vec<_> = batch.iter().map(u64::to_string).collect();
            let call = Call::new(route.clone())
                .query(list, joined.join(","))
                .query("size", "150x150")
                .query("format", "Png");
            let found: Data<Thumbnail> = self
                .fetch(&mut Actor::anonymous(), call, "pictures")
                .await?;
            out.extend(found.data.into_iter().filter_map(|thumbnail| {
                let of = picture(thumbnail.target_id?);
                Some((of, thumbnail.url()?))
            }));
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
        // Banned users are listed too, so that a terminated account is found.
        let body = json!({ "usernames": [name], "excludeBannedUsers": false });
        let call = Call::new(at::USERNAMES).json(body);
        let found: Data<WireUser> = self.fetch(&mut Actor::anonymous(), call, "user").await?;
        found
            .data
            .into_iter()
            .next()
            .map(User::from)
            .ok_or(ApiError::NotFound)
    }

    async fn is_banned(&self, user: UserId) -> Result<Option<bool>, ApiError> {
        let call = Call::new(at::USER).id("{userId}", user.0);
        let found: Value = self.fetch(&mut Actor::anonymous(), call, "user").await?;
        Ok(found.get("isBanned").and_then(Value::as_bool))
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

    async fn picture_urls(&self, wanted: &[Picture]) -> Result<Vec<(Picture, String)>, ApiError> {
        let mut users = Vec::new();
        let mut places = Vec::new();
        for picture in wanted {
            match picture {
                Picture::User(user) => users.push(user.0),
                Picture::Place(place) => places.push(place.0),
            }
        }
        let user = |id| Picture::User(UserId(id));
        let place = |id| Picture::Place(PlaceId(id));
        let mut out = self
            .thumbnails(at::HEADSHOTS, "userIds", users, user)
            .await?;
        out.extend(
            self.thumbnails(at::ASSET_THUMBNAILS, "assetIds", places, place)
                .await?,
        );
        Ok(out)
    }

    async fn picture(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        self.download(url).await
    }
}
