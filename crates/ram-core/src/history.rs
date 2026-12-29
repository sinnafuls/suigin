//! What happened and why, kept in the vault. Entries are typed: they hold no
//! text from Roblox, logs or errors, and name accounts by ID only.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use crate::account::AccountId;
use crate::error::{ApiError, LaunchError};
use crate::event::SessionHealth;

/// The oldest entry goes first.
pub const MAX_ENTRIES: usize = 500;
pub const MAX_AGE: Duration = Duration::days(14);
/// The same thing again for one account this soon is not noted twice.
const REPEAT: Duration = Duration::minutes(1);

/// Why a launch did not start a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchFailure {
    SignedOut,
    Restricted,
    SecurityCheck,
    Network,
    RateLimited,
    Roblox,
    ClientNotFound,
    SingletonHeld,
    ClientStart,
    ClientSettings,
    ExitedEarly,
    NeedsMultiInstance,
    ExperienceBan,
    Other,
}

impl From<&LaunchError> for LaunchFailure {
    fn from(error: &LaunchError) -> Self {
        match error {
            LaunchError::AccountExpired | LaunchError::Api(ApiError::SessionExpired) => {
                Self::SignedOut
            }
            LaunchError::AccountModerated | LaunchError::Api(ApiError::Moderated) => {
                Self::Restricted
            }
            LaunchError::Api(ApiError::ChallengeRequired { .. }) => Self::SecurityCheck,
            LaunchError::Api(ApiError::Network(_)) => Self::Network,
            LaunchError::Api(ApiError::RateLimited { .. }) => Self::RateLimited,
            LaunchError::Api(_) => Self::Roblox,
            LaunchError::ClientNotFound => Self::ClientNotFound,
            LaunchError::SingletonHeld => Self::SingletonHeld,
            LaunchError::Spawn(_) => Self::ClientStart,
            LaunchError::ClientSettings(_) => Self::ClientSettings,
            LaunchError::ExitedEarly => Self::ExitedEarly,
            LaunchError::NeedsMultiInstance => Self::NeedsMultiInstance,
            LaunchError::ExperienceBan(_) => Self::ExperienceBan,
            LaunchError::Cancelled | LaunchError::Unsupported(_) => Self::Other,
        }
    }
}

impl LaunchFailure {
    pub fn words(self) -> &'static str {
        match self {
            Self::SignedOut => "the account is signed out",
            Self::Restricted => "the account is restricted",
            Self::SecurityCheck => "Roblox asked for a security check",
            Self::Network => "Roblox could not be reached",
            Self::RateLimited => "Roblox is limiting requests",
            Self::Roblox => "Roblox refused it",
            Self::ClientNotFound => "no Roblox installation was found",
            Self::SingletonHeld => "another program holds Roblox's lock",
            Self::ClientStart => "the client did not start",
            Self::ClientSettings => "the client settings could not be written",
            Self::ExitedEarly => "the client closed right away",
            Self::NeedsMultiInstance => "multi-instance is off",
            Self::ExperienceBan => "banned from the experience",
            Self::Other => "it could not be started",
        }
    }
}

/// The rule a client was closed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosedFor {
    AtHome,
    Disconnected,
    LowMemory,
    WrongTitle,
    TooMany,
    NotResponding,
    NeverJoined,
    MemoryLoad,
    TimedClose,
    TimedRestart,
    BanMessage,
    SecurityMessage,
    ErrorMessage,
}

impl ClosedFor {
    pub fn words(self) -> &'static str {
        match self {
            Self::AtHome => "left at the home screen",
            Self::Disconnected => "disconnected",
            Self::LowMemory => "too little memory in use",
            Self::WrongTitle => "wrong window title",
            Self::TooMany => "too many clients",
            Self::NotResponding => "not responding",
            Self::NeverJoined => "never joined a game",
            Self::MemoryLoad => "the computer was short of memory",
            Self::TimedClose => "timed close",
            Self::TimedRestart => "timed restart",
            Self::BanMessage => "ban message on screen",
            Self::SecurityMessage => "security message on screen",
            Self::ErrorMessage => "error message on screen",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryKind {
    /// `relaunch`: Suigin's own, after a client was lost.
    LaunchQueued {
        relaunch: bool,
    },
    LaunchStarted {
        relaunch: bool,
    },
    LaunchFailed {
        why: LaunchFailure,
        relaunch: bool,
    },
    /// Without an account: Roblox refused a sign-in seen in a client's log.
    RateLimited,
    Disconnected {
        code: Option<u32>,
    },
    Crashed,
    WatcherClosed {
        rule: ClosedFor,
    },
    RejoinGaveUp {
        attempts: u32,
    },
    /// The entry's account handed its place to `to`.
    Rotated {
        to: AccountId,
    },
    GoalMet,
    Done,
    SecurityCheck,
    SignInCheck {
        health: SessionHealth,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// With the local offset of the time it was noted.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub account: Option<AccountId>,
    #[serde(flatten)]
    pub kind: HistoryKind,
}

/// Oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct History {
    entries: VecDeque<HistoryEntry>,
}

impl FromIterator<HistoryEntry> for History {
    fn from_iter<I: IntoIterator<Item = HistoryEntry>>(entries: I) -> Self {
        let mut history = Self {
            entries: entries.into_iter().collect(),
        };
        history.cap();
        history
    }
}

impl History {
    fn cap(&mut self) {
        while self.entries.len() > MAX_ENTRIES {
            self.entries.pop_front();
        }
    }

    /// `false` when it repeats what was just noted.
    pub fn record(&mut self, entry: HistoryEntry) -> bool {
        let last = self
            .entries
            .iter()
            .rev()
            .take_while(|old| (entry.at - old.at).abs() < REPEAT)
            .find(|old| old.account == entry.account);
        if last.is_some_and(|old| old.kind == entry.kind) {
            return false;
        }
        self.entries.push_back(entry);
        self.prune(entry.at);
        self.cap();
        true
    }

    /// Drops what is too old. `true` when something went.
    pub fn prune(&mut self, now: OffsetDateTime) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| now - entry.at <= MAX_AGE);
        self.entries.len() != before
    }

    pub fn newest_first(&self) -> impl Iterator<Item = &HistoryEntry> {
        self.entries.iter().rev()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const NOW: OffsetDateTime = datetime!(2030-01-20 12:00 UTC);

    fn entry(at: OffsetDateTime) -> HistoryEntry {
        HistoryEntry {
            at,
            account: None,
            kind: HistoryKind::GoalMet,
        }
    }

    #[test]
    fn the_oldest_go_past_the_count_and_the_age() {
        let mut history = History::default();
        for n in 0..MAX_ENTRIES as i64 + 3 {
            assert!(history.record(entry(NOW + Duration::minutes(n))));
        }
        assert_eq!(history.len(), MAX_ENTRIES);
        let oldest = history.newest_first().last().map(|e| e.at);
        assert_eq!(oldest, Some(NOW + Duration::minutes(3)));

        assert!(history.record(entry(NOW + MAX_AGE + Duration::days(1))));
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn a_repeat_within_a_minute_is_dropped() {
        let mut history = History::default();
        assert!(history.record(entry(NOW)));
        assert!(!history.record(entry(NOW + Duration::seconds(30))));
        assert!(history.record(entry(NOW + REPEAT)));
    }

    #[test]
    fn a_ban_reason_from_an_experience_is_not_carried() {
        let error = LaunchError::ExperienceBan("FAKE-SECRET-TEXT".into());
        let why = LaunchFailure::from(&error);
        assert_eq!(why, LaunchFailure::ExperienceBan);
    }
}
