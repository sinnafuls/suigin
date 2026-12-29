//! The rules that close and restart clients, and what holds them back.

use std::time::Duration as Span;

use ram_core::StateKind;
use ram_core::clock::Now;
use ram_core::instance::{QuietHours, RestartOverride, WatchRules};
use time::macros::time;

use super::*;

/// Both clocks moved on together.
fn at(seconds: u64) -> Now {
    Now {
        steady: Span::from_secs(1_000_000 + seconds),
        local: NOW + Duration::seconds(seconds as i64),
    }
}

impl Rig {
    async fn rules(&self, change: impl FnOnce(&mut WatchRules)) {
        let mut settings = self.engine.settings().unwrap();
        change(&mut settings.watch);
        self.engine.set_settings(settings).await.unwrap();
    }

    /// Scans every 30 seconds, from `from` to `to` inclusive.
    pub(super) async fn watch(&self, from: u64, to: u64) {
        for second in (from..=to).step_by(30) {
            self.engine.scan(at(second)).await.unwrap();
        }
    }

    fn sample(&self, process: ProcessKey, change: impl FnOnce(&mut ProcessSample)) {
        let mut running = self.processes.running.lock().unwrap();
        change(running.iter_mut().find(|s| s.key == process).unwrap());
    }

    fn closed(&self) -> Vec<ProcessKey> {
        self.processes.closed.lock().unwrap().clone()
    }
}

/// One launched client with relaunching on.
async fn one(multi: bool) -> (Rig, ProcessKey) {
    let mut rig = Rig::new(multi).await;
    rig.relaunch_policy(rig.first, 5).await;
    let process = rig.launch(rig.first).await;
    (rig, process)
}

/// The fault closed it once, and one relaunch follows after the wait.
async fn relaunched_once(rig: &mut Rig, closed_at: u64) {
    assert_eq!(rig.launches(), 1);
    rig.watch(closed_at + 30, closed_at + 90).await;
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Started { .. }
    ));
    rig.watch(closed_at + 120, closed_at + 150).await;
    assert_eq!(rig.launches(), 2);
    assert_eq!(rig.closed().len(), 1);
}

#[tokio::test]
async fn a_window_that_stays_silent_is_closed_and_relaunched_once() {
    let (mut rig, process) = one(false).await;
    rig.rules(|w| w.close_not_responding = true).await;
    let responding = |rig: &Rig, is| rig.sample(process, |s| s.responding = Some(is));
    responding(&rig, false);
    rig.watch(0, 0).await;
    for second in [10, 20] {
        rig.engine.scan(at(second)).await.unwrap();
    }
    // One answer starts the count again.
    responding(&rig, true);
    rig.engine.scan(at(25)).await.unwrap();
    responding(&rig, false);
    rig.engine.scan(at(30)).await.unwrap();
    rig.engine.scan(at(59)).await.unwrap();
    assert!(rig.closed().is_empty());
    rig.engine.scan(at(60)).await.unwrap();
    assert_eq!(rig.closed(), [process]);
    let told = rig.notices();
    assert!(
        told.iter()
            .any(|m| m == "fake_one's client was closed. It did not respond for 30 seconds.")
    );
    relaunched_once(&mut rig, 60).await;
}

#[tokio::test]
async fn sleep_and_clock_changes_close_nothing() {
    let (rig, process) = one(false).await;
    rig.rules(|w| {
        w.close_not_responding = true;
        w.timed_close = true;
        w.timed_close_after = Span::from_secs(600);
        w.restart_every_hours = Some(1);
    })
    .await;
    rig.sample(process, |s| s.responding = Some(false));
    rig.watch(0, 0).await;
    // Asleep for eight hours.
    rig.engine.scan(at(8 * 3600)).await.unwrap();
    assert!(rig.closed().is_empty());
    rig.sample(process, |s| s.responding = Some(true));
    for (step, days) in [(1, 30), (2, -30), (3, 365)] {
        let mut now = at(8 * 3600 + step * 3);
        now.local += Duration::days(days);
        rig.engine.scan(now).await.unwrap();
    }
    assert!(rig.closed().is_empty());
}

#[tokio::test]
async fn a_client_that_never_joins_is_closed_only_with_its_log() {
    let (mut rig, process) = one(false).await;
    rig.rules(|w| w.close_unjoined_after = Some(Span::from_secs(120)))
        .await;
    // Without a log nothing is known, however long it takes.
    rig.watch(0, 600).await;
    assert!(rig.closed().is_empty());
    rig.log(&[JOINING]);
    rig.watch(630, 630).await;
    assert_eq!(rig.closed(), [process]);
    relaunched_once(&mut rig, 630).await;
}

#[tokio::test]
async fn a_client_that_joined_or_was_not_started_here_stays() {
    let mut rig = Rig::new(false).await;
    rig.launch(rig.first).await;
    rig.rules(|w| w.close_unjoined_after = Some(Span::from_secs(60)))
        .await;
    let left = "[FLog::Network] Disconnection Notification. Reason: 277";
    rig.log(&[JOINING, JOINED, left]);
    rig.watch(0, 600).await;
    assert!(rig.closed().is_empty());
}

#[tokio::test]
async fn full_memory_closes_the_biggest_once_per_cooldown() {
    let mut rig = Rig::new(true).await;
    let small = rig.launch(rig.first).await;
    let big = rig.launch(rig.second).await;
    rig.sample(big, |s| s.memory_bytes = 3 << 30);
    *rig.processes.memory_load.lock().unwrap() = 95;
    rig.watch(0, 0).await;
    assert!(rig.closed().is_empty(), "off by default");
    rig.rules(|w| w.close_above_memory_load = Some(90)).await;
    rig.watch(30, 30).await;
    assert_eq!(rig.closed(), [big]);
    let told = rig.notices();
    assert!(told.iter().any(|m| m.starts_with("fake_two's client")));
    rig.watch(60, 60).await;
    assert_eq!(rig.closed(), [big]);
    rig.watch(90, 90).await;
    assert_eq!(rig.closed(), [big, small]);
}

#[tokio::test]
async fn a_timed_close_is_never_relaunched() {
    for together in [false, true] {
        let (rig, process) = one(false).await;
        rig.rules(|w| {
            w.timed_close = true;
            w.timed_close_all = together;
            w.timed_close_after = Span::from_secs(120);
        })
        .await;
        rig.watch(0, 90).await;
        assert!(rig.closed().is_empty());
        rig.watch(120, 900).await;
        tokio::task::yield_now().await;
        assert_eq!(rig.closed(), [process], "{together}");
        assert_eq!(rig.launches(), 1, "{together}");
        assert!(rig.engine.relaunches().unwrap().is_empty());
    }
}

#[tokio::test]
async fn minimising_runs_on_its_timer() {
    let (rig, process) = one(false).await;
    rig.rules(|w| w.minimise_every = Some(Span::from_secs(60)))
        .await;
    rig.watch(0, 30).await;
    assert!(rig.processes.minimised.lock().unwrap().is_empty());
    rig.watch(60, 150).await;
    assert_eq!(*rig.processes.minimised.lock().unwrap(), [process, process]);
}

async fn hourly(rig: &Rig) {
    rig.rules(|w| w.restart_every_hours = Some(1)).await;
}

#[tokio::test]
async fn a_due_client_is_restarted_without_a_relaunch_policy() {
    let mut rig = Rig::new(false).await;
    let old = rig.launch(rig.first).await;
    hourly(&rig).await;
    rig.watch(0, 3570).await;
    assert!(rig.closed().is_empty());
    rig.watch(3600, 3600).await;
    assert_eq!(rig.closed(), [old]);
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Started { .. }
    ));
    let targets = rig.launcher.targets.lock().unwrap().clone();
    assert_eq!(targets, [place(1234), place(1234)]);
    // The new client has its own hour.
    rig.watch(3630, 7200).await;
    assert_eq!(rig.launches(), 2);
}

#[tokio::test]
async fn the_accounts_own_choice_beats_the_setting() {
    for (choice, hours) in [(RestartOverride::Off, 0), (RestartOverride::Hours(2), 2)] {
        let mut rig = Rig::new(false).await;
        rig.launch(rig.first).await;
        hourly(&rig).await;
        rig.engine
            .edit_account(rig.first, |a| a.restart = choice)
            .await
            .unwrap();
        rig.watch(0, 7170).await;
        assert!(rig.closed().is_empty(), "{choice:?}");
        rig.watch(7200, 7200).await;
        assert_eq!(rig.closed().len(), usize::from(hours == 2), "{choice:?}");
    }
}

#[tokio::test]
async fn a_restart_waits_while_the_queue_is_paused() {
    let mut rig = Rig::new(false).await;
    let old = rig.launch(rig.first).await;
    hourly(&rig).await;
    rig.engine.set_queue_paused(true).unwrap();
    rig.watch(0, 5400).await;
    assert!(rig.closed().is_empty());
    rig.engine.set_queue_paused(false).unwrap();
    rig.watch(5430, 5430).await;
    assert_eq!(rig.closed(), [old]);
}

#[tokio::test]
async fn a_restart_waits_out_quiet_hours_and_a_held_account() {
    let mut rig = Rig::new(false).await;
    rig.launch(rig.first).await;
    hourly(&rig).await;
    let quiet = QuietHours {
        from: time!(00:00),
        until: time!(23:00),
    };
    let set = |quiet, state| {
        rig.engine.edit_account(rig.first, move |a| {
            a.relaunch.quiet_hours = quiet;
            a.state.kind = state;
        })
    };
    set(Some(quiet), StateKind::Ok).await.unwrap();
    rig.watch(0, 3900).await;
    assert!(rig.closed().is_empty(), "quiet hours");
    for state in [
        StateKind::Expired,
        StateKind::Moderated,
        StateKind::NeedsSecurityCheck,
        StateKind::Done,
    ] {
        set(None, state).await.unwrap();
        rig.watch(3930, 3960).await;
        assert!(rig.closed().is_empty(), "{state:?}");
    }
    set(None, StateKind::Ok).await.unwrap();
    rig.watch(3990, 3990).await;
    assert_eq!(rig.closed().len(), 1);
}

#[tokio::test]
async fn a_restart_does_not_push_out_another_client_without_multi_instance() {
    let mut rig = Rig::new(false).await;
    rig.launch(rig.first).await;
    hourly(&rig).await;
    // A client nobody here started.
    let other = ProcessKey {
        pid: 99,
        started: 99,
    };
    rig.processes.running.lock().unwrap().push(ProcessSample {
        key: other,
        memory_bytes: 1,
        cpu_percent: 0.0,
        window_title: Some("Roblox".into()),
        is_tray: false,
        responding: Some(true),
    });
    rig.watch(0, 3900).await;
    assert!(rig.closed().is_empty());
    rig.kill(other);
    rig.watch(3930, 3930).await;
    assert_eq!(rig.closed().len(), 1);
}

#[tokio::test]
async fn a_client_with_no_known_game_is_not_restarted() {
    let rig = Rig::new(false).await;
    hourly(&rig).await;
    found_running(&rig).await;
    rig.watch(0, 7200).await;
    assert!(rig.engine.instances().unwrap()[0].logged);
    assert!(rig.closed().is_empty());
}

/// A client of the first account that this run of the app did not start, with
/// its log, which shows no game.
pub(super) async fn found_running(rig: &Rig) {
    let tracker = BrowserTrackerId(42);
    rig.engine
        .edit_account(rig.first, |a| a.browser_tracker_id = Some(tracker))
        .await
        .unwrap();
    rig.processes.running.lock().unwrap().push(ProcessSample {
        key: ProcessKey {
            pid: 7,
            // The time in the log's name.
            started: 134_428_458_000_000_000,
        },
        memory_bytes: 1,
        cpu_percent: 0.0,
        window_title: Some("Roblox".into()),
        is_tray: false,
        responding: Some(true),
    });
    let text = "2026-12-27T11:50:00.000Z,1.000000,1a2b,6 [FLog::LogWin32BTId] \
                placeholder websiteBTId is 42\n";
    let name = "0.700.0.7000000_20261227T115000Z_Player_AB12C_last.log";
    std::fs::write(rig.logs.path().join(name), text).unwrap();
}

#[tokio::test]
async fn a_client_found_running_is_not_closed_for_never_joining() {
    let rig = Rig::new(false).await;
    rig.rules(|w| w.close_unjoined_after = Some(Span::from_secs(60)))
        .await;
    found_running(&rig).await;
    rig.watch(0, 600).await;
    let instances = rig.engine.instances().unwrap();
    assert!(instances[0].logged && instances[0].account == Some(rig.first));
    assert!(rig.closed().is_empty());
}

/// Roblox holds its lock, so every launch from now on fails.
fn break_launches(rig: &Rig) {
    rig.guard.release();
    *rig.guard.held_by_roblox.lock().unwrap() = true;
}

#[tokio::test]
async fn a_failed_restart_stays_within_the_relaunch_limits() {
    for (relaunch, attempts) in [(true, 2), (false, 0)] {
        let mut rig = Rig::new(true).await;
        if relaunch {
            rig.relaunch_policy(rig.first, attempts).await;
        }
        rig.launch(rig.first).await;
        // Its own, so that waiting for launches takes none of the notices.
        let mut events = rig.engine.events();
        hourly(&rig).await;
        break_launches(&rig);
        rig.watch(0, 3600).await;
        for failure in 0..=attempts {
            assert!(matches!(
                rig.outcome(rig.first).await,
                LaunchStage::Failed { .. }
            ));
            let next = 3600 + u64::from(failure) * 120;
            rig.watch(next + 30, next + 120).await;
        }
        rig.watch(4200, 9000).await;
        tokio::task::yield_now().await;
        let told: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                Event::Notice { message, .. } => Some(message),
                _ => None,
            })
            .collect();
        let counted = |words: &str| told.iter().filter(|m| m.contains(words)).count();
        assert_eq!(rig.closed().len(), 1);
        assert_eq!(rig.launches(), 1);
        assert_eq!(
            counted("could not be started again"),
            usize::from(!relaunch)
        );
        let gave_up = RelaunchStatus::GaveUp { attempts };
        let expected = relaunch.then_some((rig.first, gave_up));
        assert_eq!(
            rig.engine.relaunches().unwrap(),
            Vec::from_iter(expected),
            "{relaunch}"
        );
    }
}

#[tokio::test]
async fn a_client_the_user_is_closing_is_no_fault() {
    let (rig, process) = one(false).await;
    rig.rules(|w| w.close_not_responding = true).await;
    rig.sample(process, |s| s.responding = Some(false));
    rig.watch(0, 0).await;
    rig.engine.close_client(process).await.unwrap();
    rig.watch(30, 600).await;
    tokio::task::yield_now().await;
    assert_eq!(rig.closed(), [process]);
    assert_eq!(rig.launches(), 1);
    assert!(rig.engine.relaunches().unwrap().is_empty());
}

#[tokio::test]
async fn an_account_left_out_of_the_rules_is_not_restarted() {
    let mut rig = Rig::new(false).await;
    rig.launch(rig.first).await;
    hourly(&rig).await;
    rig.engine
        .edit_account(rig.first, |a| a.watch.skip_rules = true)
        .await
        .unwrap();
    rig.watch(0, 7200).await;
    assert!(rig.closed().is_empty());
}
