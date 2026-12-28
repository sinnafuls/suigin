//! What is known to be wrong with an account, and what that stops.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::error::ApiError;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateKind {
    #[default]
    Ok,
    /// Roblox no longer accepts the sign-in.
    Expired,
    Moderated,
    /// Only the user can answer it; the app never does.
    NeedsSecurityCheck,
    /// The last launch failed. For information only.
    LaunchFailed,
    /// The user marked the account as finished.
    Done,
}

/// What showed that an account works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proof {
    /// A session check succeeded.
    Check,
    /// A client was started.
    Launch,
    /// A new sign-in was saved.
    SignIn,
}

/// The state of an account, as saved with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountState {
    pub kind: StateKind,
    /// Plain words for the user. Never holds a secret.
    pub reason: String,
    #[serde(with = "time::serde::rfc3339::option")]
    pub since: Option<OffsetDateTime>,
}

impl AccountState {
    /// What an error from Roblox says about the account. `None` for anything
    /// that may be the network's, Roblox's or this app's fault.
    pub fn told_by(error: &ApiError) -> Option<(StateKind, &'static str)> {
        match error {
            ApiError::SessionExpired => Some((
                StateKind::Expired,
                "Roblox no longer accepts the saved sign-in.",
            )),
            ApiError::Moderated => {
                Some((StateKind::Moderated, "Roblox has restricted this account."))
            }
            ApiError::ChallengeRequired { .. } => Some((
                StateKind::NeedsSecurityCheck,
                "Roblox asked for a security check.",
            )),
            ApiError::CodeInvalidOrExpired
            | ApiError::RateLimited { .. }
            | ApiError::PinLocked
            | ApiError::NotFound
            | ApiError::Network(_)
            | ApiError::Unexpected { .. }
            | ApiError::Malformed { .. }
            | ApiError::InvalidInput(_) => None,
        }
    }

    /// No launch is attempted.
    pub fn blocks_launch(&self) -> bool {
        matches!(self.kind, StateKind::Expired | StateKind::Moderated)
    }

    /// No client is started without the user asking.
    pub fn blocks_relaunch(&self) -> bool {
        self.blocks_launch() || matches!(self.kind, StateKind::NeedsSecurityCheck | StateKind::Done)
    }

    /// The state after something went wrong, or `None` when nothing changes.
    /// A lesser problem never hides a worse one or the user's mark.
    pub fn fault(&self, kind: StateKind, reason: &str, now: OffsetDateTime) -> Option<Self> {
        use StateKind as K;
        let replaces = match kind {
            K::Expired | K::Moderated => true,
            K::NeedsSecurityCheck => {
                matches!(self.kind, K::Ok | K::LaunchFailed | K::NeedsSecurityCheck)
            }
            K::LaunchFailed => matches!(self.kind, K::Ok | K::LaunchFailed),
            K::Ok | K::Done => false,
        };
        (replaces && (self.kind != kind || self.reason != reason)).then(|| Self {
            kind,
            reason: reason.to_owned(),
            since: Some(now),
        })
    }

    /// The state after something worked, or `None` when nothing changes. Only
    /// the user clears their own mark.
    pub fn proved(&self, proof: Proof) -> Option<Self> {
        use StateKind as K;
        let clears = match proof {
            Proof::Check => matches!(self.kind, K::Expired | K::Moderated | K::NeedsSecurityCheck),
            Proof::Launch => matches!(self.kind, K::NeedsSecurityCheck | K::LaunchFailed),
            Proof::SignIn => !matches!(self.kind, K::Ok | K::Done),
        };
        clears.then(Self::default)
    }
}

/// When the account was last checked, and what came of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCheck {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// Plain words for the user. Never holds a secret.
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NetworkFailure;
    use crate::secret::RedactedBody;

    fn state(kind: StateKind) -> AccountState {
        AccountState {
            kind,
            ..AccountState::default()
        }
    }

    #[test]
    fn faults_that_are_not_the_accounts_say_nothing_about_it() {
        for error in [
            ApiError::Network(NetworkFailure::Timeout),
            ApiError::Network(NetworkFailure::Connect),
            ApiError::RateLimited { retry_after: None },
            ApiError::Unexpected {
                status: 500,
                body: RedactedBody::new("", &[]),
            },
            ApiError::Malformed { what: "reply" },
            ApiError::NotFound,
        ] {
            assert_eq!(AccountState::told_by(&error), None, "{error:?}");
        }
    }

    #[test]
    fn a_lesser_fault_hides_nothing_and_only_the_user_clears_done() {
        let now = OffsetDateTime::UNIX_EPOCH;
        for kept in [StateKind::Expired, StateKind::Moderated, StateKind::Done] {
            for lesser in [StateKind::LaunchFailed, StateKind::NeedsSecurityCheck] {
                assert_eq!(state(kept).fault(lesser, "x", now), None);
            }
        }
        for proof in [Proof::Check, Proof::Launch, Proof::SignIn] {
            assert_eq!(state(StateKind::Done).proved(proof), None);
        }
        assert_eq!(state(StateKind::Expired).proved(Proof::Launch), None);
    }
}
