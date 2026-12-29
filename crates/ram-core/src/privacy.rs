//! Clearing what Roblox's client keeps about accounts on this PC.
//! Off until its notice is accepted, and never done while a client is open.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacySettings {
    /// Empty `RobloxCookies.dat` and take accounts out of `appStorage.json`.
    pub enabled: bool,
    /// Set when the user accepted the notice. Required for everything here.
    pub notice_accepted: bool,
    /// Also remove the client's install IDs.
    pub reset_install_ids: bool,
    /// Close Roblox's idle tray process when it is all that is in the way.
    pub close_tray: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub close_tray_accepted: bool,
    /// Each browser sign-in gets an empty profile, deleted afterwards. Our own
    /// files, so it needs no notice.
    pub fresh_sign_in: bool,
    /// An account's browser profile is deleted when its window closes.
    pub clear_browser_on_close: bool,
}

impl PrivacySettings {
    pub fn on(&self) -> bool {
        self.enabled && self.notice_accepted
    }

    pub fn resets_install_ids(&self) -> bool {
        self.on() && self.reset_install_ids
    }

    pub fn closes_tray(&self) -> bool {
        self.on() && self.close_tray && self.close_tray_accepted
    }
}

/// What runs of Roblox on this PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RobloxOpen {
    #[default]
    Nothing,
    /// Only the idle process in the tray.
    Tray,
    /// A client, or a process that could not be told from one.
    Client,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileClean {
    Cleaned,
    /// There was nothing to remove.
    AlreadyClean,
    Missing,
    /// Left as it was: in use, unreadable or not what was expected.
    Failed,
}

/// What one cleanup did. Holds no content of the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanReport {
    pub cookies: FileClean,
    pub storage: FileClean,
    /// How many entries were taken out of `appStorage.json`.
    pub removed: usize,
}

impl CleanReport {
    pub fn complete(&self) -> bool {
        self.cookies != FileClean::Failed && self.storage != FileClean::Failed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanOutcome {
    /// Tried. Whether it worked is in the report.
    Done(CleanReport),
    ClientOpen,
    TrayOpen,
    /// A client is being started, or there is nothing here that can clean.
    Busy,
}

/// Why a cleanup that is due has not happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanPending {
    ClientOpen,
    TrayOpen,
    /// The last try could not clean everything. It is tried again.
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrivacyStatus {
    /// The last cleanup that did everything, since the app started.
    pub last: Option<(OffsetDateTime, CleanReport)>,
    pub pending: Option<CleanPending>,
}
