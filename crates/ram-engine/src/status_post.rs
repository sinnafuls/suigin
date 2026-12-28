//! A short summary to the Discord webhook now and then: counts and load, never
//! a name of a PC or an account.

use std::collections::HashSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use ram_core::instance::ConnectionState;
use ram_core::{Event, Severity, StateKind};

use crate::{Engine, Notifier};

/// How often the settings are looked at.
const TICK: Duration = Duration::from_secs(60);
/// After failures the posts are at most this far apart, or as far as set.
const SLOWEST: Duration = Duration::from_secs(60 * 60);
/// Load that moved less than this many points is nothing new.
const LOAD_STEP: u8 = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Report {
    cpu: u8,
    memory: u8,
    clients: usize,
    in_game: usize,
    problems: usize,
}

impl Report {
    fn differs(self, last: Self) -> bool {
        (self.clients, self.in_game, self.problems) != (last.clients, last.in_game, last.problems)
            || self.cpu.abs_diff(last.cpu) >= LOAD_STEP
            || self.memory.abs_diff(last.memory) >= LOAD_STEP
    }

    fn text(self) -> String {
        format!(
            "Suigin {}: CPU {} %, memory {} %, {} clients running, {} accounts in game, \
             {} with problems",
            env!("CARGO_PKG_VERSION"),
            self.cpu,
            self.memory,
            self.clients,
            self.in_game,
            self.problems,
        )
    }
}

#[derive(Default)]
pub(crate) struct Poster {
    /// Idle and total processor time, and when, at the last post or the start.
    since: Option<((u64, u64), Duration)>,
    last: Option<Report>,
    failures: u32,
}

fn busy(from: (u64, u64), to: (u64, u64)) -> u8 {
    let total = to.1.saturating_sub(from.1);
    let idle = to.0.saturating_sub(from.0).min(total);
    ((total - idle) * 100).checked_div(total).unwrap_or(0) as u8
}

impl Engine {
    /// Posts when a post is due and there is something new.
    pub(crate) async fn post_status(&self, notifier: &dyn Notifier, poster: &mut Poster) {
        let Ok(settings) = self.settings() else {
            return;
        };
        let Some(minutes) = settings.system.status_every else {
            *poster = Poster::default();
            return;
        };
        let every = Duration::from_secs(u64::from(minutes.max(1)) * 60);
        let wait = every
            .saturating_mul(1 << poster.failures.min(10))
            .min(SLOWEST.max(every));
        let now = self.clock.steady();
        if let Some((_, at)) = poster.since
            && now.saturating_sub(at) < wait
        {
            return;
        }
        let Some((times, memory)) = self.pc_reading().await else {
            return;
        };
        // The first look only starts the interval that CPU use is measured over.
        let Some((from, _)) = poster.since.replace((times, now)) else {
            return;
        };
        let (Ok(instances), Ok(accounts), Ok(Some(url))) = (
            self.instances(),
            self.accounts(),
            self.store.read(|data| data.secrets.discord_webhook.clone()),
        ) else {
            return;
        };
        let in_game: HashSet<_> = instances
            .iter()
            .filter(|i| i.connection == ConnectionState::InGame)
            .filter_map(|i| i.account)
            .collect();
        let report = Report {
            cpu: busy(from, times),
            memory,
            clients: instances.len(),
            in_game: in_game.len(),
            problems: accounts
                .iter()
                .filter(|a| !matches!(a.state.kind, StateKind::Ok | StateKind::Done))
                .count(),
        };
        if poster.last.is_some_and(|last| !report.differs(last)) {
            return;
        }
        if notifier.webhook(&url, &report.text()).await {
            poster.last = Some(report);
            poster.failures = 0;
            return;
        }
        if poster.failures == 0 {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: "The status could not be posted to Discord.".to_owned(),
                next_step: Some(
                    "Check the webhook address. Suigin tries again less often.".to_owned(),
                ),
            });
        }
        poster.failures = poster.failures.saturating_add(1);
    }
}

/// Runs until the engine is dropped.
pub(crate) async fn run(engine: Weak<Engine>, notifier: Arc<dyn Notifier>) {
    let mut poster = Poster::default();
    loop {
        tokio::time::sleep(TICK).await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        engine.post_status(&*notifier, &mut poster).await;
    }
}
