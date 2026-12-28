//! Place lists, the timed switch, the completion webhook and removing finished
//! accounts.

use std::time::Duration as Span;

use ram_core::StateKind;
use ram_core::clock::Now;
use ram_core::instance::QuietHours;
use ram_core::schedule::ListOwner;
use ram_core::traits::{Backup, Vault, VaultData};
use ram_core::{AccountState, ApiError};

use super::*;

mod goals;
mod progress;

const STEP: u64 = 600;

/// Scans ten minutes apart, so that six make the hour of the switch.
struct Turns {
    rig: Rig,
    steady: u64,
}

impl Turns {
    /// Two accounts of one group, each with a saved game; the first is running
    /// and its group switches every hour.
    async fn new() -> Self {
        Self::with_timer(true).await
    }

    /// As in `suigin`, which watches clients but never asks for the switches.
    async fn without_timer() -> Self {
        Self::with_timer(false).await
    }

    async fn with_timer(timer: bool) -> Self {
        Self::over(Arc::new(MemoryVault::default()), timer).await
    }

    async fn over(vault: Arc<MemoryVault>, timer: bool) -> Self {
        let mut rig = Rig::on(vault, true).await;
        if timer {
            rig.engine.run_timed_switches();
        }
        let mut settings = rig.engine.settings().unwrap();
        settings.watch.scan_interval = Span::from_secs(STEP);
        rig.engine.set_settings(settings).await.unwrap();
        for account in [rig.first, rig.second] {
            rig.engine
                .edit_account(account, |a| a.saved_target = Some(place(1234)))
                .await
                .unwrap();
        }
        rig.launch(rig.first).await;
        rig.engine
            .set_group_switch("Default", true, 1)
            .await
            .unwrap();
        let mut turns = Self { rig, steady: 0 };
        turns.scan(0).await;
        turns
    }

    /// Moves steady time on and scans once.
    async fn scan(&mut self, after: u64) {
        self.steady += after;
        let now = Now {
            steady: Span::from_secs(self.steady),
            local: NOW,
        };
        self.rig.engine.scan(now).await.unwrap();
    }

    async fn hour(&mut self) {
        for _ in 0..6 {
            self.scan(STEP).await;
        }
    }

    fn closed(&self) -> usize {
        self.rig.processes.closed.lock().unwrap().len()
    }

    fn launched(&self) -> Vec<AccountId> {
        let launched = self.rig.launcher.launched.lock().unwrap();
        launched.iter().map(|(account, _)| *account).collect()
    }

    fn enabled(&self) -> bool {
        self.rig.engine.schedules().unwrap().switches[0].enabled
    }

    async fn set_state(&self, account: AccountId, kind: StateKind) {
        self.rig
            .engine
            .change(|data| {
                let record = store::find_mut(data, account).unwrap();
                record.account.state = AccountState {
                    kind,
                    ..AccountState::default()
                };
            })
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn the_next_account_takes_over_after_the_hours() {
    let mut turns = Turns::new().await;
    // With relaunch on, a close the schedule made must still not bring it back.
    turns.rig.relaunch_policy(turns.rig.first, 3).await;
    for _ in 0..5 {
        turns.scan(STEP).await;
    }
    assert_eq!((turns.closed(), turns.launched().len()), (0, 1));
    turns.scan(STEP).await;
    assert!(matches!(
        turns.rig.outcome(turns.rig.second).await,
        LaunchStage::Started { .. }
    ));
    assert_eq!(turns.closed(), 1);
    assert_eq!(turns.launched(), [turns.rig.first, turns.rig.second]);
    // The close was the schedule's own: nothing is started again for it.
    turns.scan(STEP).await;
    assert_eq!(turns.launched().len(), 2);
    assert!(turns.enabled());
    // And the turn goes back round.
    turns.hour().await;
    turns.rig.outcome(turns.rig.first).await;
    assert_eq!(turns.launched()[2], turns.rig.first);
}

#[tokio::test]
async fn a_process_that_did_not_ask_for_switches_makes_none() {
    let mut turns = Turns::without_timer().await;
    turns.hour().await;
    turns.hour().await;
    assert_eq!((turns.closed(), turns.launched().len()), (0, 1));
    assert!(turns.enabled());
}

#[tokio::test]
async fn sleep_and_clock_changes_cause_no_burst() {
    let mut turns = Turns::new().await;
    // A night asleep counts as one scan.
    turns.scan(8 * 60 * 60).await;
    // The clock is set a week ahead; no steady time passes.
    let now = Now {
        steady: Span::from_secs(turns.steady),
        local: NOW + Duration::days(7),
    };
    turns.rig.engine.scan(now).await.unwrap();
    for _ in 0..4 {
        turns.scan(STEP).await;
    }
    assert_eq!((turns.closed(), turns.launched().len()), (0, 1));
    turns.scan(STEP).await;
    turns.rig.outcome(turns.rig.second).await;
    assert_eq!(turns.launched().len(), 2);
}

#[tokio::test]
async fn nobody_to_switch_to_is_said_once_and_the_client_stays() {
    // What the other account is, and whether it may be switched to.
    let cases = [
        (StateKind::Done, None),
        (StateKind::Expired, None),
        (StateKind::Moderated, None),
        (StateKind::NeedsSecurityCheck, None),
        (StateKind::Ok, Some("running")),
        (StateKind::Ok, Some("group")),
    ];
    for (state, other) in cases {
        let mut turns = Turns::new().await;
        turns.set_state(turns.rig.second, state).await;
        match other {
            Some("running") => {
                turns.rig.launch(turns.rig.second).await;
            }
            Some(_) => {
                // The group then holds the running account alone.
                let id = turns.rig.second;
                turns
                    .rig
                    .engine
                    .edit_account(id, |a| a.group = "other".into())
                    .await
                    .unwrap();
            }
            None => {}
        }
        let before = turns.launched().len();
        turns.rig.notices();
        for _ in 0..3 {
            turns.hour().await;
        }
        let notices = turns.rig.notices();
        let said = notices.iter().filter(|n| n.contains("not switched"));
        assert_eq!(said.count(), 1, "{state:?} {other:?}: {notices:?}");
        assert_eq!(turns.closed(), 0, "{state:?} {other:?}");
        assert_eq!(turns.launched().len(), before, "{state:?} {other:?}");
        assert!(turns.enabled());
    }
}

#[tokio::test]
async fn a_done_account_that_still_runs_hands_its_turn_on_at_once() {
    // Marked while it runs, and found running after a restart.
    for restarted in [false, true] {
        let mut turns = Turns::new().await;
        if restarted {
            // What was seen of the turn is gone, as in a new process.
            for on in [false, true] {
                let engine = &turns.rig.engine;
                engine.set_group_switch("Default", on, 1).await.unwrap();
            }
        }
        let first = turns.rig.first;
        turns.rig.engine.set_done(&[first], true).await.unwrap();
        turns.scan(1).await;
        turns.rig.outcome(turns.rig.second).await;
        assert_eq!(turns.closed(), 1, "{restarted}");
        assert_eq!(turns.launched(), [first, turns.rig.second], "{restarted}");
    }
}

#[tokio::test]
async fn enforcement_stops_the_schedule_and_never_switches() {
    for state in [
        StateKind::Expired,
        StateKind::Moderated,
        StateKind::NeedsSecurityCheck,
    ] {
        let mut turns = Turns::new().await;
        turns.set_state(turns.rig.first, state).await;
        turns.rig.notices();
        turns.hour().await;
        turns.hour().await;
        assert!(!turns.enabled(), "{state:?}");
        assert_eq!(
            (turns.closed(), turns.launched().len()),
            (0, 1),
            "{state:?}"
        );
        let notices = turns.rig.notices();
        assert!(notices.iter().any(|n| n.contains("stopped")), "{notices:?}");
        assert!(turns.rig.engine.switch_now("Default").await.is_err());
        assert_eq!(turns.launched().len(), 1);
    }

    // Kicked or banned from the game, with the client still open.
    for code in [267, 600] {
        let mut turns = Turns::new().await;
        let line = format!("[FLog::Network] Disconnection Notification. Reason: {code}");
        turns.rig.log(&[JOINING, JOINED, &line]);
        turns.hour().await;
        turns.hour().await;
        assert!(!turns.enabled(), "{code}");
        assert_eq!((turns.closed(), turns.launched().len()), (0, 1), "{code}");
        // Turned on again with that client still open, it stops again.
        turns
            .rig
            .engine
            .set_group_switch("Default", true, 1)
            .await
            .unwrap();
        turns.hour().await;
        turns.hour().await;
        assert!(!turns.enabled(), "{code}");
        assert_eq!(turns.launched().len(), 1, "{code}");
    }
}

#[tokio::test]
async fn a_failed_launch_after_a_switch_stops_the_schedule() {
    let mut turns = Turns::new().await;
    // The third account would be next if a failure were carried past.
    turns.rig.api.users.lock().unwrap().insert(
        "FAKE-COOKIE-3".into(),
        ram_core::roblox::User {
            id: UserId(3),
            name: "fake_three".into(),
            display_name: "fake_three".into(),
        },
    );
    let third = turns
        .rig
        .engine
        .add_by_cookie("FAKE-COOKIE-3".into())
        .await
        .unwrap();
    turns
        .rig
        .engine
        .edit_account(third, |a| a.saved_target = Some(place(1234)))
        .await
        .unwrap();
    turns
        .rig
        .api
        .fail_next(ApiError::Network(ram_core::NetworkFailure::Timeout));
    turns.hour().await;
    let failed = turns.rig.outcome(turns.rig.second).await;
    assert!(matches!(failed, LaunchStage::Failed { .. }), "{failed:?}");
    turns.hour().await;
    turns.hour().await;
    assert!(!turns.enabled());
    assert_eq!(turns.launched(), [turns.rig.first]);
}

#[tokio::test]
async fn a_paused_queue_and_quiet_hours_close_nothing() {
    let mut turns = Turns::new().await;
    turns.rig.engine.set_queue_paused(true).unwrap();
    turns.hour().await;
    assert_eq!((turns.closed(), turns.launched().len()), (0, 1));
    assert!(turns.rig.engine.switch_now("Default").await.is_err());
    assert_eq!(turns.closed(), 0);

    let time = turns.rig.engine.clock.wall().time();
    let quiet = Some(QuietHours {
        from: time - Duration::hours(1),
        until: time + Duration::hours(1),
    });
    let account = turns.rig.first;
    turns
        .rig
        .engine
        .edit_account(account, |a| a.relaunch.quiet_hours = quiet)
        .await
        .unwrap();
    turns.rig.engine.set_queue_paused(false).unwrap();
    turns.hour().await;
    assert_eq!((turns.closed(), turns.launched().len()), (0, 1));
    // What the user asks for still happens.
    turns.rig.engine.switch_now("Default").await.unwrap();
    turns.rig.outcome(turns.rig.second).await;
    assert_eq!(turns.closed(), 1);
}

#[tokio::test]
async fn nothing_is_closed_when_the_next_cannot_start_right_away() {
    let mut turns = Turns::new().await;
    let mut settings = turns.rig.engine.settings().unwrap();
    settings.launch.min_launch_gap = Some(Span::from_secs(24 * 60 * 60));
    turns.rig.engine.set_settings(settings).await.unwrap();
    turns.rig.launch(turns.rig.second).await;
    let processes: Vec<_> = {
        let running = turns.rig.processes.running.lock().unwrap();
        running.iter().map(|p| p.key).collect()
    };
    turns.rig.kill(processes[1]);
    turns.scan(STEP).await;
    turns.hour().await;
    assert_eq!((turns.closed(), turns.launched().len()), (0, 2));
}

#[tokio::test]
async fn a_list_starts_its_current_place_and_keeps_its_position() {
    let mut rig = Rig::new(false).await;
    let owner = ListOwner::Account(rig.first);
    let engine = rig.engine.clone();
    let none = engine.start_list(&owner).unwrap_err();
    assert!(none.explain().message.contains("done"));
    engine
        .add_places(&owner, vec![place(1), place(1234)])
        .await
        .unwrap();
    engine.skip_place(&owner).await.unwrap();
    engine.start_list(&owner).unwrap();
    rig.outcome(rig.first).await;
    assert_eq!(rig.launcher.targets.lock().unwrap()[0], place(1234));

    // The position and the marks are in the file.
    engine.set_place_done(&owner, 1, true).await.unwrap();
    let file = engine
        .store
        .blocking(|vault| vault.open(&VaultKey::WindowsUser))
        .await
        .unwrap()
        .unwrap();
    let saved = file.schedules;
    let list = saved.list(&owner).unwrap();
    assert_eq!((list.at, list.places[1].done), (1, true));
    assert!(engine.start_list(&owner).is_err(), "it does not wrap");
    engine.set_list_wrap(&owner, true).await.unwrap();
    engine.start_list(&owner).unwrap();
    rig.outcome(rig.first).await;
    engine.set_place_done(&owner, 0, true).await.unwrap();
    assert!(engine.start_list(&owner).is_err());
    assert_eq!(rig.launches(), 2);
}

#[derive(Default)]
struct Told(Mutex<Vec<String>>);

#[async_trait]
impl Notifier for Told {
    fn toast(&self, _: &str, _: &str) {}
    async fn webhook(&self, url: &SecretString, _: &str) -> bool {
        self.0.lock().unwrap().push(url.expose().clone());
        true
    }
    async fn completion(&self, _: &SecretString, body: &str) -> bool {
        self.0.lock().unwrap().push(body.to_owned());
        false
    }
}

#[tokio::test]
async fn a_done_mark_is_posted_without_the_hidden_username_and_fails_once() {
    let mut rig = Rig::new(false).await;
    let told = Arc::new(Told::default());
    let engine = rig.engine.clone();
    engine.notify_with(told.clone());
    let plain = Some("http://example.com/hook".into());
    assert!(engine.set_completion_webhook(plain).await.is_err());
    let hook = Some("https://example.com/hook".into());
    engine.set_completion_webhook(hook).await.unwrap();
    let mut settings = engine.settings().unwrap();
    settings.general.hide_usernames = true;
    engine.set_settings(settings).await.unwrap();
    rig.notices();

    engine
        .set_done(&[rig.first, rig.second], true)
        .await
        .unwrap();
    let sent = async {
        while told.0.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Span::from_secs(5), sent)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&told.0.lock().unwrap()[0]).unwrap();
    let stamp = body["timestamp"].as_str().unwrap().to_owned();
    assert_eq!(
        body,
        serde_json::json!({
            "event": "account_done",
            "account_id": rig.first,
            "user_id": 1,
            "reason": "marked_done",
            "timestamp": stamp,
        })
    );
    assert!(stamp.ends_with('Z'), "{stamp}");
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    let notices = rig.notices();
    let failures = notices.iter().filter(|n| n.contains("webhook"));
    assert_eq!(failures.count(), 1, "{notices:?}");

    // The saved addresses are tested without being handed out.
    assert!(!engine.test_discord_webhook().await.unwrap());
    let discord = Some("https://discord.com/api/webhooks/1/FAKE".into());
    engine.set_discord_webhook(discord).await.unwrap();
    assert!(engine.test_discord_webhook().await.unwrap());
}

/// Refuses every save once told to.
struct Breaking {
    inner: MemoryVault,
    broken: std::sync::atomic::AtomicBool,
}

impl Vault for Breaking {
    fn needs_password(&self) -> Result<bool, VaultError> {
        self.inner.needs_password()
    }
    fn exists(&self) -> bool {
        self.inner.exists()
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open(key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(VaultError::Corrupt("the disk is full"));
        }
        self.inner.save(data, key)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        self.inner.backups()
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open_backup(name, key)
    }
}

#[tokio::test]
async fn finished_accounts_go_only_after_a_backup() {
    let vault = Arc::new(Breaking {
        inner: MemoryVault::default(),
        broken: Default::default(),
    });
    let api = MockApi::default()
        .with_user("FAKE-COOKIE-1", 1, "fake_one")
        .with_user("FAKE-COOKIE-2", 2, "fake_two");
    let engine = Engine::build(
        Store::new(vault.clone()),
        Arc::new(api),
        Arc::new(NoImporter),
        None,
    );
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    let first = engine.add_by_cookie("FAKE-COOKIE-1".into()).await.unwrap();
    let second = engine.add_by_cookie("FAKE-COOKIE-2".into()).await.unwrap();
    engine.set_done(&[first], true).await.unwrap();
    let ids = [first, second];

    vault
        .broken
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(engine.remove_finished(&ids).await.is_err());
    assert_eq!(engine.accounts().unwrap().len(), 2);

    vault
        .broken
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(engine.remove_finished(&ids).await.unwrap(), [first]);
    assert_eq!(engine.accounts().unwrap().len(), 1);
    // The newest backup still holds the removed account.
    let backup = engine.backups().await.unwrap().remove(0);
    let old = vault
        .open_backup(&backup.name, &VaultKey::WindowsUser)
        .unwrap();
    assert_eq!(old.accounts.len(), 2);
}

#[tokio::test]
async fn an_older_file_does_not_start_a_schedule() {
    let turns = Turns::new().await;
    let engine = turns.rig.engine;
    engine.flush().await.unwrap();
    engine
        .edit_account(turns.rig.first, |a| a.alias = "new".into())
        .await
        .unwrap();
    let backup = engine.backups().await.unwrap().pop().unwrap();
    engine.set_group_switch("Default", true, 1).await.unwrap();
    engine
        .restore_backup(backup.name, VaultKey::WindowsUser)
        .await
        .unwrap();
    assert!(!engine.schedules().unwrap().any_enabled());
}
