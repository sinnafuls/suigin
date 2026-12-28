//! A turn of the timed switch goes on after a restart of the app.

use ram_core::schedule::GroupSwitch;
use ram_core::traits::VaultKey;

use super::*;

fn kept(vault: &MemoryVault) -> GroupSwitch {
    let data = vault.open(&VaultKey::WindowsUser).unwrap();
    data.schedules.switches[0].clone()
}

#[tokio::test]
async fn a_restart_goes_on_with_the_turn_and_counts_no_downtime() {
    let vault = Arc::new(MemoryVault::default());
    let mut before = Turns::over(vault.clone(), true).await;
    for _ in 0..3 {
        before.scan(STEP).await;
    }
    before.rig.engine.close().await.unwrap();
    let account = before.rig.first;
    drop(before);
    assert_eq!(kept(&vault).active, Some(account));
    assert_eq!(kept(&vault).ran, Span::from_secs(3 * STEP));

    let mut after = Turns::over(vault.clone(), true).await;
    for _ in 0..2 {
        after.scan(STEP).await;
    }
    assert_eq!((after.closed(), after.launched().len()), (0, 1));
    after.scan(STEP).await;
    after.rig.outcome(after.rig.second).await;
    assert_eq!(after.closed(), 1);
    assert_eq!(after.launched(), [after.rig.first, after.rig.second]);
}

#[tokio::test]
async fn progress_is_written_once_a_minute_and_takes_no_backup() {
    let vault = Arc::new(MemoryVault::default());
    let mut turns = Turns::over(vault.clone(), true).await;
    let mut settings = turns.rig.engine.settings().unwrap();
    settings.watch.scan_interval = Span::from_secs(20);
    turns.rig.engine.set_settings(settings).await.unwrap();
    // Lets the launch be recorded, which is a change with a backup of its own.
    while turns.rig.engine.accounts().unwrap()[0].last_used.is_none() {
        tokio::task::yield_now().await;
    }
    turns.rig.engine.flush().await.unwrap();
    let backups = vault.backups().unwrap().len();

    for ran in [0, 0, 60, 60, 60, 120] {
        turns.scan(20).await;
        assert_eq!(kept(&vault).ran.as_secs(), ran);
    }
    // Closing the app writes what the last scan saw.
    turns.scan(20).await;
    turns.rig.engine.close().await.unwrap();
    assert_eq!(kept(&vault).ran.as_secs(), 140);
    assert_eq!(vault.backups().unwrap().len(), backups);
}

#[tokio::test]
async fn a_switch_is_written_at_once_and_turning_off_forgets_the_turn() {
    let vault = Arc::new(MemoryVault::default());
    let mut turns = Turns::over(vault.clone(), true).await;
    turns.scan(STEP).await;
    let next = turns.rig.engine.switch_now("Default").await.unwrap();
    assert_eq!(kept(&vault).active, Some(next));
    assert_eq!(kept(&vault).ran, Span::ZERO);

    turns
        .rig
        .engine
        .set_group_switch("Default", false, 1)
        .await
        .unwrap();
    assert_eq!(kept(&vault).active, None);
}
