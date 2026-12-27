//! Which clients [`WatchRules`] says to close, and why. Nothing here acts.

use std::fmt;
use std::time::Duration;

use ram_core::instance::{ConnectionState, ProcessKey, WatchRules};
use ram_core::traits::ProcessSample;
use time::OffsetDateTime;

/// Memory and title are only judged once a client has had time to start.
pub const START_GRACE: Duration = Duration::from_secs(30);
/// A teleport may pass through the home screen for a moment.
pub const HOME_GRACE: Duration = Duration::from_secs(5);

/// One client as last seen.
#[derive(Clone, Copy, Debug)]
pub struct Observed<'a> {
    pub sample: &'a ProcessSample,
    /// `None` when no log has been matched.
    pub connection: Option<&'a ConnectionState>,
    /// When `connection` began.
    pub since: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    AtHome,
    Disconnected { minimum: Duration },
    LowMemory { memory_mb: u64, limit_mb: u64 },
    WrongTitle,
    TooMany { limit: u32 },
}

impl fmt::Display for CloseReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AtHome => f.write_str("It returned to the home screen"),
            Self::Disconnected { minimum } => {
                write!(f, "It was disconnected for {} seconds", minimum.as_secs())
            }
            Self::LowMemory {
                memory_mb,
                limit_mb,
            } => write!(f, "It used {memory_mb} MB, under the {limit_mb} MB limit"),
            Self::WrongTitle => f.write_str("Its window title was not the expected one"),
            Self::TooMany { limit } => write!(f, "More than {limit} clients were running"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Close {
    pub process: ProcessKey,
    pub reason: CloseReason,
}

fn lasted(from: OffsetDateTime, now: OffsetDateTime, at_least: Duration) -> bool {
    Duration::try_from(now - from).is_ok_and(|age| age >= at_least)
}

fn own_reason(rules: &WatchRules, seen: &Observed, now: OffsetDateTime) -> Option<CloseReason> {
    let held = |minimum| seen.since.is_some_and(|since| lasted(since, now, minimum));
    match seen.connection {
        Some(ConnectionState::Home) if rules.close_at_home && held(HOME_GRACE) => {
            return Some(CloseReason::AtHome);
        }
        Some(ConnectionState::Disconnected { .. }) => {
            if let Some(minimum) = rules.close_disconnected_after.filter(|&m| held(m)) {
                return Some(CloseReason::Disconnected { minimum });
            }
        }
        _ => {}
    }
    if !lasted(crate::process_started_at(seen.sample.key), now, START_GRACE) {
        return None;
    }
    let memory_mb = seen.sample.memory_bytes / (1024 * 1024);
    if let Some(limit_mb) = rules.close_below_memory_mb.filter(|&l| memory_mb < l) {
        return Some(CloseReason::LowMemory {
            memory_mb,
            limit_mb,
        });
    }
    match (&rules.close_unless_title, &seen.sample.window_title) {
        (Some(expected), Some(title)) if expected != title => Some(CloseReason::WrongTitle),
        _ => None,
    }
}

/// What to close now. Tray processes are never counted or closed. With
/// `ignore_existing`, clients started before `watching_since` are not closed,
/// though they still count towards `max_instances`, whose excess is taken from
/// the newest of the others.
pub fn evaluate(
    rules: &WatchRules,
    clients: &[Observed],
    watching_since: OffsetDateTime,
    now: OffsetDateTime,
) -> Vec<Close> {
    if !rules.enabled {
        return Vec::new();
    }
    let clients = clients.iter().filter(|c| !c.sample.is_tray);
    let running = clients.clone().count();
    let mut closes = Vec::new();
    let mut kept = Vec::new();
    for seen in clients {
        let process = seen.sample.key;
        if rules.ignore_existing && crate::process_started_at(process) < watching_since {
            continue;
        }
        match own_reason(rules, seen, now) {
            Some(reason) => closes.push(Close { process, reason }),
            None => kept.push(process),
        }
    }
    if let Some(limit) = rules.max_instances {
        let excess = (running - closes.len()).saturating_sub(limit as usize);
        kept.sort_by_key(|p| std::cmp::Reverse((p.started, p.pid)));
        closes.extend(kept.into_iter().take(excess).map(|process| Close {
            process,
            reason: CloseReason::TooMany { limit },
        }));
    }
    closes
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::testing::key;

    const NOW: OffsetDateTime = datetime!(2026-12-27 12:00 UTC);
    const WATCHING: OffsetDateTime = datetime!(2026-12-27 11:00 UTC);

    fn sample(pid: u32, age_seconds: i64) -> ProcessSample {
        ProcessSample {
            key: key(pid, NOW - time::Duration::seconds(age_seconds)),
            memory_bytes: 500 * 1024 * 1024,
            cpu_percent: 1.0,
            window_title: Some("Roblox".to_owned()),
            is_tray: false,
        }
    }

    fn reasons(rules: &WatchRules, clients: &[Observed]) -> Vec<(u32, CloseReason)> {
        evaluate(rules, clients, WATCHING, NOW)
            .into_iter()
            .map(|c| (c.process.pid, c.reason))
            .collect()
    }

    fn one(
        rules: &WatchRules,
        sample: &ProcessSample,
        connection: &ConnectionState,
        seconds: i64,
    ) -> Vec<(u32, CloseReason)> {
        reasons(
            rules,
            &[Observed {
                sample,
                connection: Some(connection),
                since: Some(NOW - time::Duration::seconds(seconds)),
            }],
        )
    }

    fn lost() -> ConnectionState {
        ConnectionState::Disconnected {
            code: Some(277),
            reason: "lost".to_owned(),
        }
    }

    #[test]
    fn nothing_by_default() {
        let client = sample(1, 100);
        assert!(one(&WatchRules::default(), &client, &lost(), 9999).is_empty());
    }

    #[test]
    fn home_and_disconnected() {
        let rules = WatchRules {
            close_at_home: true,
            close_disconnected_after: Some(Duration::from_secs(60)),
            ..WatchRules::default()
        };
        let client = sample(1, 10);
        let home = ConnectionState::Home;
        assert!(one(&rules, &client, &home, 4).is_empty());
        assert_eq!(one(&rules, &client, &home, 5), [(1, CloseReason::AtHome)]);
        assert!(one(&rules, &client, &lost(), 59).is_empty());
        let minimum = Duration::from_secs(60);
        assert_eq!(
            one(&rules, &client, &lost(), 60),
            [(1, CloseReason::Disconnected { minimum })]
        );
        assert!(one(&rules, &client, &ConnectionState::InGame, 600).is_empty());
        let off = WatchRules {
            enabled: false,
            ..rules
        };
        assert!(one(&off, &client, &home, 600).is_empty());
    }

    #[test]
    fn memory_and_title_wait_for_the_start() {
        let memory = WatchRules {
            close_below_memory_mb: Some(600),
            ..WatchRules::default()
        };
        let title = WatchRules {
            close_unless_title: Some("Other".to_owned()),
            ..WatchRules::default()
        };
        let state = ConnectionState::InGame;
        for rules in [&memory, &title] {
            assert!(one(rules, &sample(1, 29), &state, 1).is_empty());
            assert_eq!(one(rules, &sample(1, 30), &state, 1).len(), 1);
        }
        let windowless = ProcessSample {
            window_title: None,
            ..sample(1, 99)
        };
        assert!(one(&title, &windowless, &state, 1).is_empty());
    }

    #[test]
    fn tray_and_existing_clients_are_left_alone() {
        let rules = WatchRules {
            close_at_home: true,
            close_below_memory_mb: Some(9999),
            max_instances: Some(0),
            ..WatchRules::default()
        };
        let tray = ProcessSample {
            is_tray: true,
            ..sample(1, 100)
        };
        let home = ConnectionState::Home;
        assert!(one(&rules, &tray, &home, 100).is_empty());
        let existing = sample(2, 2 * 3600);
        assert!(one(&rules, &existing, &home, 100).is_empty());
        let all = WatchRules {
            ignore_existing: false,
            ..rules
        };
        assert_eq!(one(&all, &existing, &home, 100).len(), 1);
    }

    #[test]
    fn only_the_newest_excess_is_closed() {
        let rules = WatchRules {
            max_instances: Some(2),
            ..WatchRules::default()
        };
        let tray = ProcessSample {
            is_tray: true,
            ..sample(4, 1)
        };
        let samples = [sample(1, 7200), sample(2, 300), sample(3, 200), tray];
        let observe = |sample| Observed {
            sample,
            connection: None,
            since: None,
        };
        let clients: Vec<_> = samples.iter().map(observe).collect();
        assert_eq!(
            reasons(&rules, &clients),
            [(3, CloseReason::TooMany { limit: 2 })]
        );
        assert!(reasons(&rules, &clients[..2]).is_empty());
    }
}
