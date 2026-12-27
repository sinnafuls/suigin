//! Running clients: what they are doing and what we may do about it.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, Time};

use crate::account::{AccountId, JobId, PlaceId, UniverseId};

/// A process, identified so that a reused PID is never mistaken for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessKey {
    pub pid: u32,
    /// Creation time in Windows FILETIME units.
    pub started: u64,
}

/// Screen rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessPriority {
    Low,
    BelowNormal,
    #[default]
    Normal,
    AboveNormal,
}

/// Connection state, read from the client's log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ConnectionState {
    Starting,
    Joining,
    InGame,
    Disconnected {
        code: Option<u32>,
        reason: String,
    },
    /// Back at the Roblox home screen.
    Home,
    Exited {
        crashed: bool,
    },
}

/// One row of the dashboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstanceSnapshot {
    pub process: ProcessKey,
    /// `None` for a client we did not start and cannot match.
    pub account: Option<AccountId>,
    pub connection: ConnectionState,
    pub place: Option<PlaceId>,
    pub universe: Option<UniverseId>,
    pub job: Option<JobId>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub joined_at: Option<OffsetDateTime>,
    pub memory_bytes: u64,
    /// Share of the whole machine, 0 to 100.
    pub cpu_percent: f32,
    pub last_error: Option<String>,
}

/// Limits on automatic relaunching, so a broken game cannot loop forever.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RelaunchPolicy {
    pub enabled: bool,
    pub max_attempts: u32,
    pub cooldown: Duration,
    /// Attempts are forgotten after this long connected.
    pub reset_after: Duration,
    pub quiet_hours: Option<QuietHours>,
}

impl Default for RelaunchPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            max_attempts: 5,
            cooldown: Duration::from_secs(60),
            reset_after: Duration::from_secs(600),
            quiet_hours: None,
        }
    }
}

/// Why a lost client has not been relaunched yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RelaunchStatus {
    /// Cooling down before attempt `attempt` of `limit`.
    Waiting {
        attempt: u32,
        limit: u32,
        #[serde(with = "time::serde::rfc3339")]
        until: OffsetDateTime,
    },
    QuietHours,
    GaveUp {
        attempts: u32,
    },
}

/// Local-time window with no relaunches. May cross midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHours {
    pub from: Time,
    pub until: Time,
}

impl QuietHours {
    pub fn contains(&self, now: Time) -> bool {
        if self.from <= self.until {
            self.from <= now && now < self.until
        } else {
            now >= self.from || now < self.until
        }
    }
}

/// Conditions under which the watcher closes a client. All off by default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchRules {
    pub enabled: bool,
    pub ignore_existing: bool,
    pub close_at_home: bool,
    pub close_disconnected_after: Option<Duration>,
    pub close_below_memory_mb: Option<u64>,
    pub close_unless_title: Option<String>,
    pub max_instances: Option<u32>,
    pub remember_windows: bool,
    pub scan_interval: Duration,
}

impl Default for WatchRules {
    fn default() -> Self {
        Self {
            enabled: true,
            ignore_existing: true,
            close_at_home: false,
            close_disconnected_after: None,
            close_below_memory_mb: None,
            close_unless_title: None,
            max_instances: None,
            remember_windows: false,
            scan_interval: Duration::from_secs(3),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::time;

    #[test]
    fn quiet_hours_cross_midnight() {
        let night = QuietHours {
            from: time!(23:00),
            until: time!(7:00),
        };
        assert!(night.contains(time!(23:00)));
        assert!(night.contains(time!(3:00)));
        assert!(!night.contains(time!(7:00)));
        assert!(!night.contains(time!(12:00)));
        let day = QuietHours {
            from: time!(9:00),
            until: time!(17:00),
        };
        assert!(day.contains(time!(9:00)));
        assert!(!day.contains(time!(17:00)));
    }
}
