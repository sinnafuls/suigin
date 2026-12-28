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
/// How long a window may go without responding, without a break.
pub const HUNG_LIMIT: Duration = Duration::from_secs(30);

/// One client as last seen.
#[derive(Clone, Copy, Debug)]
pub struct Observed<'a> {
    pub sample: &'a ProcessSample,
    /// `None` when no log has been matched.
    pub connection: Option<&'a ConnectionState>,
    /// When `connection` began.
    pub since: Option<OffsetDateTime>,
    /// The client belongs to a known account.
    pub tracked: bool,
    /// How long the watcher has seen it. See [`crate::ages`].
    pub age: Duration,
    /// How long its window has not responded without a break.
    pub hung: Duration,
    /// It was started here, its own log is matched and shows no game joined,
    /// and it is not being left by the user.
    pub unjoined: bool,
    /// Hours between restarts, only while it could be started again at once.
    pub restart_hours: Option<u32>,
    /// Its account is left out of the rules. It still counts towards
    /// `max_instances`.
    pub exempt: bool,
}

/// What a scan says about the PC rather than about one client.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pc {
    /// Percentage of memory in use. `None` while no client may be closed for
    /// it, such as during the cooldown.
    pub memory_load: Option<u8>,
    /// The time to close all clients together has come.
    pub close_all: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    AtHome,
    Disconnected { minimum: Duration },
    LowMemory { memory_mb: u64, limit_mb: u64 },
    WrongTitle,
    TooMany { limit: u32 },
    NotResponding,
    NeverJoined { after: Duration },
    MemoryLoad { load: u8, limit: u8 },
    TimedClose { after: Duration },
    TimedRestart { hours: u32 },
}

impl CloseReason {
    /// Something was wrong with the client, so it is worth starting again.
    pub fn is_fault(self) -> bool {
        match self {
            Self::Disconnected { .. }
            | Self::LowMemory { .. }
            | Self::WrongTitle
            | Self::NotResponding
            | Self::NeverJoined { .. }
            | Self::MemoryLoad { .. } => true,
            Self::AtHome
            | Self::TooMany { .. }
            | Self::TimedClose { .. }
            | Self::TimedRestart { .. } => false,
        }
    }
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
            Self::NotResponding => {
                write!(f, "It did not respond for {} seconds", HUNG_LIMIT.as_secs())
            }
            Self::NeverJoined { after } => {
                write!(f, "It did not join a game in {} seconds", after.as_secs())
            }
            Self::MemoryLoad { load, limit } => write!(
                f,
                "The PC's memory was {load} % full (limit {limit} %) and it used the most"
            ),
            Self::TimedClose { after } => {
                write!(f, "Its {} minutes were up", after.as_secs() / 60)
            }
            Self::TimedRestart { hours } => {
                write!(f, "It was due for its restart every {hours} h")
            }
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
    if rules.close_not_responding && seen.hung >= HUNG_LIMIT {
        return Some(CloseReason::NotResponding);
    }
    if let Some(after) = rules.close_unjoined_after
        && seen.unjoined
        && seen.age >= after
    {
        return Some(CloseReason::NeverJoined { after });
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

/// A timer the user set, which counts before anything found wrong.
fn timer_reason(rules: &WatchRules, seen: &Observed, pc: &Pc) -> Option<CloseReason> {
    let after = rules.timed_close_after;
    let due = if rules.timed_close_all {
        pc.close_all
    } else {
        seen.age >= after
    };
    (rules.timed_close && due).then_some(CloseReason::TimedClose { after })
}

/// What to close now, each client once. Tray processes are never counted or closed. With
/// `ignore_existing`, clients started before `watching_since` are not closed,
/// though they still count towards `max_instances`, whose excess is taken from
/// the newest of the others. At most one client is closed for a restart, and
/// one for the PC's memory, which only happens when nothing else is closed.
pub fn evaluate(
    rules: &WatchRules,
    clients: &[Observed],
    watching_since: OffsetDateTime,
    now: OffsetDateTime,
    pc: &Pc,
) -> Vec<Close> {
    if !rules.enabled {
        return Vec::new();
    }
    let clients = clients.iter().filter(|c| !c.sample.is_tray);
    let running = clients.clone().count();
    let mut closes = Vec::new();
    let mut kept = Vec::new();
    let mut restarting = false;
    for seen in clients {
        let process = seen.sample.key;
        let existed = rules.ignore_existing && crate::process_started_at(process) < watching_since;
        if seen.exempt || existed {
            continue;
        }
        let restart = seen.restart_hours.filter(|&hours| {
            !restarting && seen.age >= Duration::from_secs(u64::from(hours) * 3600)
        });
        let reason = timer_reason(rules, seen, pc).or_else(|| match restart {
            Some(hours) => {
                restarting = true;
                Some(CloseReason::TimedRestart { hours })
            }
            None => own_reason(rules, seen, now),
        });
        match reason {
            Some(reason) => closes.push(Close { process, reason }),
            None => kept.push((process, seen)),
        }
    }
    if let Some(limit) = rules.max_instances {
        let excess = (running - closes.len()).saturating_sub(limit as usize);
        kept.sort_by_key(|(p, _)| std::cmp::Reverse((p.started, p.pid)));
        closes.extend(kept.iter().take(excess).map(|&(process, _)| Close {
            process,
            reason: CloseReason::TooMany { limit },
        }));
    }
    // What is already being closed frees memory, so that is waited for.
    if closes.is_empty()
        && let Some(limit) = rules.close_above_memory_load
        && let Some(load) = pc.memory_load.filter(|&load| load >= limit)
        && let Some(&(process, _)) = kept
            .iter()
            .filter(|(_, seen)| seen.tracked)
            .max_by_key(|(_, seen)| seen.sample.memory_bytes)
    {
        closes.push(Close {
            process,
            reason: CloseReason::MemoryLoad { load, limit },
        });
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
            responding: Some(true),
        }
    }

    fn observe<'a>(sample: &'a ProcessSample) -> Observed<'a> {
        Observed {
            sample,
            connection: None,
            since: None,
            tracked: true,
            age: Duration::ZERO,
            hung: Duration::ZERO,
            unjoined: false,
            restart_hours: None,
            exempt: false,
        }
    }

    fn reasons(rules: &WatchRules, clients: &[Observed]) -> Vec<(u32, CloseReason)> {
        evaluate(rules, clients, WATCHING, NOW, &Pc::default())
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
                connection: Some(connection),
                since: Some(NOW - time::Duration::seconds(seconds)),
                ..observe(sample)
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
    fn the_new_rules_are_off_by_default() {
        let client = sample(1, 100_000);
        let seen = Observed {
            age: Duration::from_secs(100_000),
            hung: Duration::from_secs(1000),
            unjoined: true,
            ..observe(&client)
        };
        let pc = Pc {
            memory_load: Some(100),
            close_all: true,
        };
        let rules = WatchRules::default();
        assert!(evaluate(&rules, &[seen], WATCHING, NOW, &pc).is_empty());
    }

    #[test]
    fn hung_unjoined_and_timed() {
        let after = Duration::from_secs(120);
        let rules = WatchRules {
            close_not_responding: true,
            close_unjoined_after: Some(after),
            ..WatchRules::default()
        };
        let client = sample(1, 100);
        let seen = observe(&client);
        let hung = |hung| Observed {
            hung: Duration::from_secs(hung),
            ..seen
        };
        assert!(reasons(&rules, &[hung(29)]).is_empty());
        assert_eq!(
            reasons(&rules, &[hung(30)]),
            [(1, CloseReason::NotResponding)]
        );
        let waited = |age, unjoined| Observed {
            age: Duration::from_secs(age),
            unjoined,
            ..seen
        };
        assert!(reasons(&rules, &[waited(119, true)]).is_empty());
        assert!(reasons(&rules, &[waited(9999, false)]).is_empty());
        assert_eq!(
            reasons(&rules, &[waited(120, true)]),
            [(1, CloseReason::NeverJoined { after })]
        );

        // Both timers and a fault: one close, for the first of them.
        let all = WatchRules {
            timed_close: true,
            timed_close_after: after,
            ..rules
        };
        let everything = Observed {
            age: Duration::from_secs(3600),
            restart_hours: Some(1),
            ..hung(30)
        };
        assert_eq!(
            reasons(&all, &[everything]),
            [(1, CloseReason::TimedClose { after })]
        );
        let restart = WatchRules {
            timed_close: false,
            ..all
        };
        assert_eq!(
            reasons(&restart, &[everything]),
            [(1, CloseReason::TimedRestart { hours: 1 })]
        );
        let other = sample(2, 100);
        let second = Observed {
            sample: &other,
            hung: Duration::ZERO,
            ..everything
        };
        assert_eq!(reasons(&restart, &[everything, second]).len(), 1);
    }

    #[test]
    fn memory_takes_the_biggest_tracked_client() {
        let rules = WatchRules {
            close_above_memory_load: Some(90),
            ..WatchRules::default()
        };
        let sized = |pid, age, megabytes: u64| ProcessSample {
            memory_bytes: megabytes << 20,
            ..sample(pid, age)
        };
        let samples = [
            sized(1, 100, 900),
            sized(2, 100, 2000),
            // Each bigger, and none of them to be touched.
            sized(3, 100, 5000),
            sized(4, 2 * 3600, 6000),
            ProcessSample {
                is_tray: true,
                ..sized(5, 100, 7000)
            },
        ];
        let mut clients: Vec<_> = samples.iter().map(observe).collect();
        clients[2].tracked = false;
        let at = |load| {
            let pc = Pc {
                memory_load: load,
                close_all: false,
            };
            let closes = evaluate(&rules, &clients, WATCHING, NOW, &pc);
            closes.iter().map(|c| c.process.pid).collect::<Vec<_>>()
        };
        assert_eq!(at(Some(90)), [2]);
        assert!(at(Some(89)).is_empty());
        assert!(at(None).is_empty());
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
        let clients: Vec<_> = samples.iter().map(observe).collect();
        assert_eq!(
            reasons(&rules, &clients),
            [(3, CloseReason::TooMany { limit: 2 })]
        );
        assert!(reasons(&rules, &clients[..2]).is_empty());
    }

    #[test]
    fn an_account_left_out_is_never_closed_but_still_counts() {
        let rules = WatchRules {
            enabled: true,
            close_not_responding: true,
            max_instances: Some(1),
            ..WatchRules::default()
        };
        let (old, new) = (sample(1, 600), sample(2, 60));
        let kept = Observed {
            hung: HUNG_LIMIT,
            restart_hours: Some(0),
            exempt: true,
            ..observe(&new)
        };
        // The excess is taken from the other one, though it is older.
        let closed = reasons(&rules, &[observe(&old), kept]);
        assert_eq!(closed, [(1, CloseReason::TooMany { limit: 1 })]);
    }
}
