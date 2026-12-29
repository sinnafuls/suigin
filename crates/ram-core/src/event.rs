//! Events the engine broadcasts. The GUI, CLI and local API render from these.
//! They contain no secrets by construction.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::account::AccountId;
use crate::error::Explanation;
use crate::instance::{InstanceSnapshot, ProcessKey, RelaunchStatus};
use crate::memory::Marker;
use crate::roblox::Presence;
use crate::state::AccountState;

/// Whether an account can still sign in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionHealth {
    #[default]
    Unknown,
    Healthy,
    /// Works, but has not been refreshed for a long time.
    Stale,
    Expired,
    Moderated,
}

/// Where one account is in the launch queue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum LaunchStage {
    Queued,
    /// Waiting until `until` because of the delay or a rate limit.
    Waiting {
        #[serde(with = "time::serde::rfc3339")]
        until: OffsetDateTime,
        rate_limited: bool,
    },
    Authenticating,
    Starting,
    Started {
        process: Option<ProcessKey>,
    },
    Failed {
        message: String,
        next_step: String,
    },
    Cancelled,
}

impl LaunchStage {
    pub fn failed(why: Explanation) -> Self {
        Self::Failed {
            message: why.message,
            next_step: why.next_step,
        }
    }

    pub fn is_final(&self) -> bool {
        matches!(
            self,
            Self::Started { .. } | Self::Failed { .. } | Self::Cancelled
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Accounts, sessions, favourites or settings changed. Fetch them again.
    DataChanged,
    /// What script hosts and their files say changed. Fetch it again.
    ScriptsChanged,
    Launch {
        account: AccountId,
        #[serde(flatten)]
        stage: LaunchStage,
    },
    QueuePaused {
        paused: bool,
    },
    Instance {
        instance: InstanceSnapshot,
    },
    InstanceGone {
        process: ProcessKey,
        account: Option<AccountId>,
    },
    /// `None` when there is nothing to wait for any more.
    Relaunch {
        account: AccountId,
        status: Option<RelaunchStatus>,
    },
    Presence {
        presences: Vec<Presence>,
    },
    Health {
        account: AccountId,
        health: SessionHealth,
    },
    /// Sent when the state or its reason changes.
    AccountState {
        account: AccountId,
        state: AccountState,
    },
    /// How far a session check of several accounts is.
    CheckProgress {
        done: usize,
        total: usize,
    },
    /// A client's memory held a marker and it was closed. Never the text.
    MemoryMarker {
        account: AccountId,
        marker: Marker,
    },
    Notice {
        severity: Severity,
        message: String,
        next_step: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_event_has_a_flat_shape() {
        let event = Event::Launch {
            account: AccountId(uuid::Uuid::nil()),
            stage: LaunchStage::Queued,
        };
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"type":"launch","account":"00000000-0000-0000-0000-000000000000","stage":"queued"}"#
        );
    }
}
