//! Whether to start an account's client again, within [`RelaunchPolicy`].
//!
//! Every time comes from the caller. Cooldowns, attempts and resets are
//! counted in steady time, so changing the PC's clock cannot cause a burst of
//! relaunches. Quiet hours are read from the local wall time.

use std::collections::HashMap;
use std::time::Duration;

use ram_core::account::AccountId;
use ram_core::clock::Now;
use ram_core::instance::{ConnectionState, ProcessKey, RelaunchPolicy};
use time::OffsetDateTime;

use crate::logs::CLIENT_LEFT;
use crate::rules::CloseReason;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Nothing is wrong, or the user meant it.
    Idle,
    /// Cooling down until then.
    Wait {
        until: OffsetDateTime,
    },
    QuietHours,
    /// Start a client now, closing the old one first if it still runs. This
    /// counts as an attempt.
    Relaunch {
        attempt: u32,
    },
    /// The limit is reached. `reason` is for the user.
    GaveUp {
        reason: String,
    },
}

/// The longest wait between two tries while Roblox refuses sign-ins.
const LONGEST_BACKOFF: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct Tracked {
    client: Option<ProcessKey>,
    /// Closed by a rule or already replaced: what it still does means nothing.
    done: bool,
    connected_since: Option<Duration>,
    lost_at: Option<Duration>,
    attempts: u32,
    /// Sign-ins refused in a row because there were too many.
    refusals: u32,
    last_attempt: Option<Duration>,
    /// The end of the cooldown last reported: in steady time, and as shown.
    shown: Option<(Duration, OffsetDateTime)>,
}

impl Tracked {
    /// Forgets old attempts once a connection has held long enough.
    fn settle(&mut self, policy: &RelaunchPolicy, now: Now) {
        let stable = self
            .connected_since
            .is_some_and(|since| now.steady.saturating_sub(since) >= policy.reset_after);
        if stable {
            self.attempts = 0;
            self.last_attempt = None;
        }
    }
}

#[derive(Default)]
pub struct RelaunchTracker {
    accounts: HashMap<AccountId, Tracked>,
}

impl RelaunchTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Report an account's client on every scan, and once more when it ends
    /// (with [`crate::logs::exit_state`]). Reports about a client older than
    /// the newest one seen are ignored.
    pub fn observe(
        &mut self,
        account: AccountId,
        client: ProcessKey,
        state: &ConnectionState,
        policy: &RelaunchPolicy,
        now: Now,
    ) {
        let tracked = self.accounts.entry(account).or_default();
        if tracked.client.is_some_and(|c| c.started > client.started) {
            return;
        }
        if tracked.client != Some(client) {
            tracked.client = Some(client);
            tracked.done = false;
            tracked.connected_since = None;
            tracked.lost_at = None;
        }
        if tracked.done {
            return;
        }
        tracked.settle(policy, now);
        if *state == ConnectionState::InGame {
            tracked.connected_since.get_or_insert(now.steady);
            tracked.lost_at = None;
            tracked.refusals = 0;
            return;
        }
        tracked.connected_since = None;
        let failed = match state {
            ConnectionState::Disconnected { code, .. } => *code != Some(CLIENT_LEFT),
            ConnectionState::Exited { crashed } => *crashed,
            // Home is the user's choice; starting and joining are progress.
            _ => false,
        };
        if failed {
            tracked.lost_at.get_or_insert(now.steady);
        } else {
            tracked.lost_at = None;
        }
    }

    /// Call before closing a client because of a watch rule. A client closed
    /// for a fault is relaunched; one closed for being at home or over the
    /// instance limit is not.
    pub fn closed_by_rule(
        &mut self,
        account: AccountId,
        client: ProcessKey,
        reason: CloseReason,
        policy: &RelaunchPolicy,
        now: Now,
    ) {
        let tracked = self.accounts.entry(account).or_default();
        tracked.settle(policy, now);
        // Its loss was already answered with a relaunch that is still waiting.
        let answered = tracked.client == Some(client) && tracked.done && tracked.lost_at.is_none();
        tracked.client = Some(client);
        tracked.done = true;
        tracked.connected_since = None;
        if answered {
            return;
        }
        tracked.lost_at = reason
            .is_fault()
            .then(|| tracked.lost_at.unwrap_or(now.steady));
    }

    /// The relaunch decided on could not start a client.
    pub fn launch_failed(&mut self, account: AccountId, now: Now) {
        self.accounts.entry(account).or_default().lost_at = Some(now.steady);
    }

    /// Roblox let nobody sign in because there were too many. Waiting helps, so
    /// the attempt does not count towards the limit; each refusal in a row
    /// doubles the wait instead.
    pub fn refused(&mut self, account: AccountId) {
        let tracked = self.accounts.entry(account).or_default();
        tracked.attempts = tracked.attempts.saturating_sub(1);
        tracked.refusals = tracked.refusals.saturating_add(1);
    }

    /// The user closed, launched or removed the account by hand: start over.
    pub fn forget(&mut self, account: AccountId) {
        self.accounts.remove(&account);
    }

    /// Relaunches so far without a stable connection.
    pub fn attempts(&self, account: AccountId) -> u32 {
        self.accounts.get(&account).map_or(0, |t| t.attempts)
    }

    pub fn decide(&mut self, account: AccountId, policy: &RelaunchPolicy, now: Now) -> Decision {
        let Some(tracked) = self.accounts.get_mut(&account) else {
            return Decision::Idle;
        };
        let Some(lost_at) = tracked.lost_at.filter(|_| policy.enabled) else {
            return Decision::Idle;
        };
        if tracked.attempts >= policy.max_attempts {
            return Decision::GaveUp {
                reason: format!(
                    "Relaunching stopped after {} attempts without a stable connection.",
                    tracked.attempts
                ),
            };
        }
        let from = tracked.last_attempt.map_or(lost_at, |at| at.max(lost_at));
        let doubled = 1 << tracked.refusals.saturating_sub(1).min(10);
        let wait = policy.cooldown.saturating_mul(doubled);
        let wait = wait.min(LONGEST_BACKOFF).max(policy.cooldown);
        let ready = from.saturating_add(wait);
        if now.steady < ready {
            let left = (ready - now.steady)
                .try_into()
                .unwrap_or(time::Duration::MAX);
            let fresh = now.local.saturating_add(left);
            // The two clocks are read a moment apart. Keep the time already
            // shown unless the PC's clock was really changed.
            let until = match tracked.shown {
                Some((of, shown))
                    if of == ready && (fresh - shown).abs() < time::Duration::seconds(2) =>
                {
                    shown
                }
                _ => fresh,
            };
            tracked.shown = Some((ready, until));
            return Decision::Wait { until };
        }
        if policy
            .quiet_hours
            .is_some_and(|q| q.contains(now.local.time()))
        {
            return Decision::QuietHours;
        }
        tracked.attempts += 1;
        tracked.last_attempt = Some(now.steady);
        tracked.lost_at = None;
        tracked.done = true;
        Decision::Relaunch {
            attempt: tracked.attempts,
        }
    }
}

#[cfg(test)]
mod tests {
    use ram_core::instance::QuietHours;
    use time::macros::{datetime, time};

    use super::*;

    const START: OffsetDateTime = datetime!(2026-12-27 22:00 +2);
    const CRASH: ConnectionState = ConnectionState::Exited { crashed: true };

    fn policy() -> RelaunchPolicy {
        RelaunchPolicy {
            enabled: true,
            max_attempts: 3,
            cooldown: Duration::from_secs(60),
            reset_after: Duration::from_secs(600),
            quiet_hours: None,
        }
    }

    fn at(seconds: i64) -> Now {
        Now {
            steady: Duration::from_secs((1_000_000 + seconds).unsigned_abs()),
            local: START + time::Duration::seconds(seconds),
        }
    }

    fn client(n: u32) -> ProcessKey {
        ProcessKey {
            pid: n,
            started: n.into(),
        }
    }

    fn attempt(n: u32) -> Decision {
        Decision::Relaunch { attempt: n }
    }

    #[test]
    fn a_game_that_always_fails_stops_at_the_limit() {
        let (mut tracker, account, policy) =
            (RelaunchTracker::new(), AccountId::random(), policy());
        let mut relaunches = 0;
        let mut current = 1;
        for second in 0..10_000 {
            tracker.observe(account, client(current), &CRASH, &policy, at(second));
            match tracker.decide(account, &policy, at(second)) {
                Decision::Relaunch { .. } => {
                    relaunches += 1;
                    current += 1;
                }
                Decision::GaveUp { reason } => assert!(reason.contains("3 attempts")),
                _ => {}
            }
        }
        assert_eq!(relaunches, 3);
    }

    #[test]
    fn refused_sign_ins_back_off_and_never_use_up_the_attempts() {
        let (mut tracker, account, policy) =
            (RelaunchTracker::new(), AccountId::random(), policy());
        let mut current = 1;
        let mut tries = Vec::new();
        tracker.refused(account);
        for second in 0..4000 {
            tracker.observe(account, client(current), &CRASH, &policy, at(second));
            match tracker.decide(account, &policy, at(second)) {
                Decision::Relaunch { attempt } => {
                    assert_eq!(attempt, 1);
                    tries.push(second);
                    current += 1;
                    tracker.refused(account);
                }
                Decision::GaveUp { .. } => panic!("gave up"),
                _ => {}
            }
        }
        let waits: Vec<_> = tries.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(tries[0], 60);
        assert_eq!(waits, [121, 241, 481, 901, 901, 901]);
        // Let in again, a crash is answered after the usual wait.
        let game = ConnectionState::InGame;
        tracker.observe(account, client(current), &game, &policy, at(5000));
        tracker.observe(account, client(current), &CRASH, &policy, at(5001));
        assert_eq!(tracker.decide(account, &policy, at(5061)), attempt(1));
    }

    #[test]
    fn cooldown_failed_launches_and_reset() {
        let (mut tracker, account, policy) =
            (RelaunchTracker::new(), AccountId::random(), policy());
        assert_eq!(tracker.decide(account, &policy, at(0)), Decision::Idle);
        tracker.observe(account, client(1), &CRASH, &policy, at(0));
        assert_eq!(
            tracker.decide(account, &policy, at(59)),
            Decision::Wait {
                until: at(60).local
            }
        );
        assert_eq!(tracker.decide(account, &policy, at(60)), attempt(1));
        // The replaced client reported again is not a new failure.
        tracker.observe(account, client(1), &CRASH, &policy, at(61));
        assert_eq!(tracker.decide(account, &policy, at(121)), Decision::Idle);
        tracker.launch_failed(account, at(122));
        assert_eq!(tracker.decide(account, &policy, at(182)), attempt(2));

        let game = ConnectionState::InGame;
        tracker.observe(account, client(2), &game, &policy, at(200));
        tracker.observe(account, client(2), &CRASH, &policy, at(799));
        assert_eq!(tracker.decide(account, &policy, at(900)), attempt(3));
        tracker.observe(account, client(3), &game, &policy, at(1000));
        tracker.observe(account, client(3), &CRASH, &policy, at(1600));
        assert_eq!(tracker.decide(account, &policy, at(1660)), attempt(1));
        // A late report about an earlier client changes nothing.
        tracker.observe(account, client(2), &CRASH, &policy, at(1700));
        assert_eq!(tracker.decide(account, &policy, at(1900)), Decision::Idle);
    }

    #[test]
    fn the_users_own_choices_are_respected() {
        let policy = policy();
        let disconnected = |code| ConnectionState::Disconnected {
            code: Some(code),
            reason: String::new(),
        };
        let (left, kicked) = (disconnected(CLIENT_LEFT), disconnected(267));
        let closed = ConnectionState::Exited { crashed: false };
        for choice in [&left, &ConnectionState::Home, &closed] {
            let (mut tracker, account) = (RelaunchTracker::new(), AccountId::random());
            tracker.observe(account, client(1), &kicked, &policy, at(0));
            tracker.observe(account, client(1), choice, &policy, at(1));
            assert_eq!(tracker.decide(account, &policy, at(999)), Decision::Idle);
        }
    }

    #[test]
    fn rule_closures_relaunch_only_for_faults() {
        let policy = policy();
        let closed = ConnectionState::Exited { crashed: false };
        let fault = CloseReason::Disconnected {
            minimum: Duration::from_secs(1),
        };
        for (reason, expected) in [
            (fault, attempt(1)),
            (CloseReason::AtHome, Decision::Idle),
            (CloseReason::TooMany { limit: 1 }, Decision::Idle),
            (CloseReason::NotResponding, attempt(1)),
            (
                CloseReason::NeverJoined {
                    after: Duration::from_secs(1),
                },
                attempt(1),
            ),
            (
                CloseReason::MemoryLoad {
                    load: 95,
                    limit: 90,
                },
                attempt(1),
            ),
            (
                CloseReason::TimedClose {
                    after: Duration::from_secs(60),
                },
                Decision::Idle,
            ),
            (CloseReason::TimedRestart { hours: 1 }, Decision::Idle),
        ] {
            let (mut tracker, account) = (RelaunchTracker::new(), AccountId::random());
            tracker.closed_by_rule(account, client(1), reason, &policy, at(0));
            tracker.observe(account, client(1), &closed, &policy, at(1));
            assert_eq!(tracker.decide(account, &policy, at(60)), expected);
        }
    }

    #[test]
    fn disabled_and_quiet_hours_over_midnight() {
        let (mut tracker, account) = (RelaunchTracker::new(), AccountId::random());
        let quiet = RelaunchPolicy {
            quiet_hours: Some(QuietHours {
                from: time!(23:00),
                until: time!(7:00),
            }),
            ..policy()
        };
        tracker.observe(account, client(1), &CRASH, &quiet, at(0));
        let off = RelaunchPolicy::default();
        assert_eq!(tracker.decide(account, &off, at(999)), Decision::Idle);
        for hours in [1, 3, 8] {
            let now = at(hours * 3600);
            assert_eq!(tracker.decide(account, &quiet, now), Decision::QuietHours);
        }
        let morning = at(9 * 3600);
        assert_eq!(tracker.decide(account, &quiet, morning), attempt(1));
    }

    #[test]
    fn changing_the_pcs_clock_does_not_cut_a_cooldown_short() {
        let (mut tracker, account, policy) =
            (RelaunchTracker::new(), AccountId::random(), policy());
        tracker.observe(account, client(1), &CRASH, &policy, at(0));
        // A day later by the PC's clock, a second later in truth.
        let jumped = Now {
            local: at(86_400).local,
            ..at(1)
        };
        assert!(matches!(
            tracker.decide(account, &policy, jumped),
            Decision::Wait { .. }
        ));
        let turned_back = Now {
            local: at(-86_400).local,
            ..at(60)
        };
        assert_eq!(tracker.decide(account, &policy, turned_back), attempt(1));
    }

    #[test]
    fn a_fault_is_answered_once() {
        let account = AccountId::random();
        let mut tracker = RelaunchTracker::new();
        let gone = ConnectionState::Disconnected {
            code: Some(277),
            reason: "Lost connection".into(),
        };
        tracker.observe(account, client(1), &gone, &policy(), at(0));
        assert_eq!(
            tracker.decide(account, &policy(), at(60)),
            Decision::Relaunch { attempt: 1 }
        );
        // The relaunch waits in the queue and a rule closes the old client.
        let reason = CloseReason::NotResponding;
        tracker.closed_by_rule(account, client(1), reason, &policy(), at(61));
        assert_eq!(tracker.decide(account, &policy(), at(600)), Decision::Idle);
    }
}
