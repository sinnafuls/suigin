//! How long things have been so, counted only while the watcher was looking.
//!
//! Every timed rule reads this clock. It runs on steady time, so changing the
//! PC's clock does nothing to it, and it skips long gaps between scans, so time
//! spent asleep is not held against a client.

use std::collections::HashMap;
use std::time::Duration;

use ram_core::instance::ProcessKey;

/// A scan this much later than it was due followed a gap, such as sleep.
const LATE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct Client {
    first_seen: Duration,
    hung_since: Option<Duration>,
}

#[derive(Default)]
pub struct Ages {
    awake: Duration,
    last_scan: Option<Duration>,
    clients: HashMap<ProcessKey, Client>,
}

impl Ages {
    /// Call once per scan, first. `interval` is the wait between scans.
    pub fn tick(&mut self, steady: Duration, interval: Duration) {
        let Some(last) = self.last_scan.replace(steady) else {
            return;
        };
        let passed = steady.saturating_sub(last);
        if passed > interval.saturating_add(LATE) {
            self.awake += interval;
            // Nobody saw what the windows did meanwhile.
            for client in self.clients.values_mut() {
                client.hung_since = None;
            }
        } else {
            self.awake += passed;
        }
    }

    /// The time counted so far. Only differences mean anything.
    pub fn now(&self) -> Duration {
        self.awake
    }

    /// Report every client on every scan. Returns for how long it has been
    /// seen, and for how long its window has not responded without a break.
    pub fn see(&mut self, client: ProcessKey, responding: Option<bool>) -> (Duration, Duration) {
        let now = self.awake;
        let seen = self.clients.entry(client).or_insert(Client {
            first_seen: now,
            hung_since: None,
        });
        if responding == Some(false) {
            seen.hung_since.get_or_insert(now);
        } else {
            seen.hung_since = None;
        }
        let hung = seen.hung_since.map_or(Duration::ZERO, |since| now - since);
        (now - seen.first_seen, hung)
    }

    pub fn forget(&mut self, client: ProcessKey) {
        self.clients.remove(&client);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: ProcessKey = ProcessKey { pid: 1, started: 1 };

    fn seconds(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_response_breaks_the_streak_and_a_gap_counts_for_nothing() {
        let mut ages = Ages::default();
        let mut at = |steady, responding| {
            ages.tick(seconds(steady), seconds(3));
            ages.see(KEY, responding)
        };
        assert_eq!(at(100, Some(false)), (seconds(0), seconds(0)));
        assert_eq!(at(130, Some(false)), (seconds(30), seconds(30)));
        assert_eq!(at(133, Some(true)), (seconds(33), seconds(0)));
        assert_eq!(at(136, Some(false)), (seconds(36), seconds(0)));
        assert_eq!(at(139, None), (seconds(39), seconds(0)));
        assert_eq!(at(142, Some(false)), (seconds(42), seconds(0)));
        // Eight hours asleep: one scan's worth of age, and a new streak.
        assert_eq!(at(29_000, Some(false)), (seconds(45), seconds(0)));
        assert_eq!(at(29_030, Some(false)), (seconds(75), seconds(30)));
    }
}
