//! Removing finished accounts by itself.

use std::sync::atomic::{AtomicBool, Ordering};

use ram_core::schedule::ListOwner;
use ram_core::traits::{Backup, Vault, VaultData};
use ram_core::{AccountState, StateKind};

use super::*;

/// Keeps no backup once told to: the save works, and the copy cannot be read.
#[derive(Default)]
struct NoBackups {
    inner: MemoryVault,
    broken: AtomicBool,
    read_back: AtomicBool,
}

impl Vault for NoBackups {
    fn exists(&self) -> bool {
        self.inner.exists()
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        self.inner.needs_password()
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open(key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        self.inner.save(data, key)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        self.inner.backups()
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(VaultError::VerifyFailed);
        }
        self.read_back.store(true, Ordering::SeqCst);
        self.inner.open_backup(name, key)
    }
}

async fn switch_on(rig: &Rig) {
    rig.engine.run_timed_switches();
    let mut settings = rig.engine.settings().unwrap();
    settings.general.remove_finished = true;
    settings.watch.scan_interval = std::time::Duration::from_secs(600);
    rig.engine.set_settings(settings).await.unwrap();
}

async fn mark_done(rig: &Rig, account: AccountId) {
    rig.engine
        .edit_account(account, |a| {
            a.state = AccountState {
                kind: StateKind::Done,
                ..AccountState::default()
            };
        })
        .await
        .unwrap();
}

fn has(rig: &Rig, account: AccountId) -> bool {
    let accounts = rig.engine.accounts().unwrap();
    accounts.iter().any(|a| a.id == account)
}

async fn scans(rig: &Rig, count: usize) {
    for _ in 0..count {
        rig.engine.scan(NOW).await.unwrap();
    }
}

#[tokio::test]
async fn nothing_is_removed_unless_asked_for() {
    let rig = Rig::new(true).await;
    rig.engine.run_timed_switches();
    mark_done(&rig, rig.first).await;
    scans(&rig, 3).await;
    assert!(has(&rig, rig.first));
}

#[tokio::test]
async fn the_client_is_closed_before_the_account_goes() {
    let mut rig = Rig::new(true).await;
    let client = rig.launch(rig.first).await;
    scans(&rig, 1).await;
    switch_on(&rig).await;
    mark_done(&rig, rig.first).await;
    scans(&rig, 1).await;
    assert_eq!(*rig.processes.closed.lock().unwrap(), [client]);
    assert!(
        has(&rig, rig.first),
        "removed before its client was seen gone"
    );
    scans(&rig, 1).await;
    assert!(!has(&rig, rig.first));
    assert!(has(&rig, rig.second));
    assert_eq!(rig.engine.take_removed_finished(), [rig.first]);
}

#[tokio::test]
async fn an_account_waiting_to_launch_stays_until_the_queue_is_done_with_it() {
    let rig = Rig::new(true).await;
    switch_on(&rig).await;
    rig.engine.set_queue_paused(true).unwrap();
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    mark_done(&rig, rig.first).await;
    scans(&rig, 2).await;
    assert!(has(&rig, rig.first));
    rig.engine.cancel_launch(rig.first).unwrap();
    scans(&rig, 1).await;
    assert!(!has(&rig, rig.first));
}

#[tokio::test]
async fn without_a_readable_backup_the_account_stays_and_it_is_said_once() {
    let vault = Arc::new(NoBackups::default());
    let engine = Engine::build(
        Store::new(vault.clone()),
        Arc::new(MockApi::default().with_user("FAKE-COOKIE-1", 1, "fake_one")),
        Arc::new(NoImporter),
        Some(ClientParts {
            launcher: Arc::new(FakeLauncher {
                processes: Arc::default(),
                launched: Mutex::default(),
                targets: Mutex::default(),
            }),
            guard: Arc::new(MockGuard::default()),
            processes: Arc::new(MockProcesses::default()),
            log_folder: std::env::temp_dir().join("suigin-test-no-logs"),
        }),
    );
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    let account = engine.add_by_cookie("FAKE-COOKIE-1".into()).await.unwrap();
    engine.run_timed_switches();
    let mut settings = engine.settings().unwrap();
    settings.general.remove_finished = true;
    engine.set_settings(settings).await.unwrap();
    engine
        .edit_account(account, |a| a.state.kind = StateKind::Done)
        .await
        .unwrap();
    let mut events = engine.events();
    vault.broken.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        engine.scan(NOW).await.unwrap();
    }
    assert_eq!(engine.accounts().unwrap().len(), 1);
    let mut notices = 0;
    while let Ok(event) = events.try_recv() {
        notices += usize::from(matches!(event, Event::Notice { .. }));
    }
    assert_eq!(notices, 1);

    // Off and on again tries once more, and reads the backup back.
    vault.broken.store(false, Ordering::SeqCst);
    for on in [false, true] {
        let mut settings = engine.settings().unwrap();
        settings.general.remove_finished = on;
        engine.set_settings(settings).await.unwrap();
        engine.scan(NOW).await.unwrap();
    }
    assert!(engine.accounts().unwrap().is_empty());
    assert!(vault.read_back.load(Ordering::SeqCst));
}

#[tokio::test]
async fn the_next_account_takes_the_turn_before_the_finished_one_goes() {
    let mut rig = Rig::new(true).await;
    for account in [rig.first, rig.second] {
        rig.engine
            .edit_account(account, |a| a.saved_target = Some(place(1234)))
            .await
            .unwrap();
    }
    rig.launch(rig.first).await;
    rig.engine
        .set_group_switch("Default", true, 5)
        .await
        .unwrap();
    switch_on(&rig).await;
    scans(&rig, 1).await;
    mark_done(&rig, rig.first).await;
    scans(&rig, 1).await;
    assert!(matches!(
        rig.outcome(rig.second).await,
        LaunchStage::Started { .. }
    ));
    scans(&rig, 2).await;
    assert!(!has(&rig, rig.first));
    assert!(has(&rig, rig.second));
    assert_eq!(rig.launches(), 2);
    let kept = rig.engine.schedules().unwrap();
    assert_eq!(kept.switch("Default").unwrap().active, Some(rig.second));
    assert!(kept.list(&ListOwner::Account(rig.first)).is_none());
}

#[tokio::test]
async fn an_import_turns_it_off() {
    let rig = Rig::new(true).await;
    switch_on(&rig).await;
    rig.engine
        .commit_import(ram_core::traits::ImportPreview::default(), false)
        .await
        .unwrap();
    assert!(!rig.engine.settings().unwrap().general.remove_finished);
}
