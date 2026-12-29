//! Domain types, errors, secrets, traits, events and settings. No I/O.
//!
//! These are the contracts between crates. Only the lead changes them.

pub mod account;
pub mod challenge;
pub mod clock;
pub mod error;
pub mod event;
pub mod goals;
pub mod groups;
pub mod history;
pub mod instance;
pub mod memory;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
pub mod moderation;
pub mod place_file;
pub mod power;
pub mod privacy;
pub mod proxy;
pub mod quick_login;
pub mod remote;
pub mod roblox;
pub mod schedule;
pub mod scripts;
pub mod secret;
pub mod server_pick;
pub mod settings;
pub mod state;
pub mod status;
pub mod system;
pub mod traits;
pub mod tuning;

pub use account::{
    Account, AccountId, AccountRecord, BrowserTrackerId, Credential, GroupKey, JobId, JoinTarget,
    PlaceId, PrivateCode, UniverseId, UserId,
};
pub use error::{
    ApiError, Explain, Explanation, LaunchError, NetworkFailure, VaultError, WatchError,
};
pub use event::{Event, LaunchStage, SessionHealth, Severity};
pub use secret::{RedactedBody, Secret, SecretString};
pub use state::{AccountState, Proof, SessionCheck, StateKind};
pub use status::StatusCounts;
