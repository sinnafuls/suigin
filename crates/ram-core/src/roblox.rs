//! Data returned by Roblox's web API, in our own terms.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::account::{JobId, PlaceId, PrivateCode, UniverseId, UserId};
use crate::secret::SecretString;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: UserId,
    pub name: String,
    pub display_name: String,
}

/// A successful sign-in.
#[derive(Clone, Debug)]
pub struct NewLogin {
    pub user: User,
    pub cookie: SecretString,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceKind {
    #[default]
    Offline,
    Online,
    InGame,
    InStudio,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub user: UserId,
    pub kind: PresenceKind,
    /// Place and job are hidden by Roblox unless the viewer may join.
    pub place: Option<PlaceId>,
    pub universe: Option<UniverseId>,
    pub job: Option<JobId>,
    pub last_location: Option<String>,
}

/// One page of results. `next` is passed back to get the following page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServerOrder {
    #[default]
    FewestPlayersFirst,
    MostPlayersFirst,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GameServer {
    pub job: JobId,
    pub playing: u32,
    pub max_players: u32,
    pub ping_ms: Option<u32>,
    pub fps: Option<f32>,
    /// Opaque thumbnails keys, used by the player finder.
    pub player_tokens: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateServer {
    /// What changes are addressed to. Not every reply carries it.
    pub id: Option<u64>,
    pub name: String,
    pub owner: Option<User>,
    pub access_code: PrivateCode,
    pub playing: u32,
    pub max_players: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub place: PlaceId,
    pub universe: Option<UniverseId>,
    pub name: String,
    pub creator: Option<String>,
    pub playing: Option<u64>,
}

/// Result of asking to join a specific server without starting a client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinProbe {
    Reachable { address: Option<IpAddr> },
    Full,
    Gone,
    NoAccess,
    Other { status: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowPrivacy {
    Everyone,
    Followers,
    Following,
    Friends,
    NoOne,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinState {
    pub enabled: bool,
    pub unlocked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outfit {
    pub id: u64,
    pub name: String,
}

/// Assets Roblox refused to put on because the account does not own them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WearResult {
    pub missing_assets: Vec<u64>,
}

/// Something Roblox has a square picture of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    /// A user's face.
    User(UserId),
    /// A game's icon.
    Place(PlaceId),
}
