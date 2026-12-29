use ram_core::history::{ClosedFor, HistoryKind, LaunchFailure};
use ram_core::traits::Vault;

use super::*;

fn kinds(rig: &Rig) -> Vec<(Option<AccountId>, HistoryKind)> {
    let mut all = rig.engine.history().unwrap();
    all.reverse();
    all.into_iter().map(|e| (e.account, e.kind)).collect()
}

fn saved(vault: &MemoryVault) -> usize {
    vault.open(&VaultKey::WindowsUser).unwrap().history.len()
}

#[tokio::test]
async fn a_launch_and_a_rule_closing_it_are_noted() {
    let mut rig = Rig::new(false).await;
    let first = rig.first;
    rig.launch(first).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.enabled = true;
    settings.watch.close_unjoined_after = Some(std::time::Duration::from_secs(60));
    rig.engine.set_settings(settings).await.unwrap();
    rig.log(&[JOINING]);
    rig.watch(0, 600).await;

    let noted = kinds(&rig);
    let relaunch = false;
    assert_eq!(
        noted[..2],
        [
            (Some(first), HistoryKind::LaunchQueued { relaunch }),
            (Some(first), HistoryKind::LaunchStarted { relaunch }),
        ]
    );
    assert!(noted.iter().any(|(_, kind)| matches!(
        kind,
        HistoryKind::WatcherClosed {
            rule: ClosedFor::NeverJoined | ClosedFor::AtHome
        }
    )));
}

#[tokio::test]
async fn entries_take_no_backup_and_are_written_at_close() {
    let vault = Arc::new(MemoryVault::default());
    let rig = Rig::on(vault.clone(), false).await;
    let backups = vault.backups().unwrap().len();
    rig.engine.note(rig.first, HistoryKind::GoalMet);
    rig.engine.note(rig.first, HistoryKind::Done);
    assert_eq!(saved(&vault), 0);

    rig.engine.close().await.unwrap();
    assert_eq!(saved(&vault), 2);
    assert_eq!(vault.backups().unwrap().len(), backups);

    rig.engine.clear_history().await.unwrap();
    assert_eq!(saved(&vault), 0);
}

#[tokio::test]
async fn nothing_is_noted_when_off() {
    let rig = Rig::new(false).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.general.keep_history = false;
    rig.engine.set_settings(settings).await.unwrap();
    rig.engine.note(rig.first, HistoryKind::Done);
    assert!(rig.engine.history().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_launch_keeps_no_text_and_no_secret() {
    let vault = Arc::new(MemoryVault::default());
    let rig = Rig::on(vault.clone(), false).await;
    let error = LaunchError::ExperienceBan("FAKE-SECRET-REASON".into());
    let why = LaunchFailure::from(&error);
    let relaunch = false;
    rig.engine
        .note(rig.first, HistoryKind::LaunchFailed { why, relaunch });
    let written = serde_json::to_string(&rig.engine.history().unwrap()).unwrap();
    for secret in ["FAKE-SECRET-REASON", "FAKE-COOKIE", "fake_one"] {
        assert!(!written.contains(secret), "{written}");
    }
}

#[tokio::test]
async fn restoring_a_backup_keeps_what_happened_since() {
    let vault = Arc::new(MemoryVault::default());
    let rig = Rig::on(vault.clone(), false).await;
    let oldest = vault.backups().unwrap().pop().unwrap();
    rig.engine.note(rig.first, HistoryKind::Done);
    rig.engine
        .restore_backup(oldest.name, VaultKey::WindowsUser)
        .await
        .unwrap();
    assert_eq!(kinds(&rig).len(), 1);
}
