//! A stop the user asks for ends the process at once; a rule's close asks the
//! window first.

use super::*;

#[tokio::test]
async fn a_users_stop_ends_the_process_at_once() {
    let mut rig = Rig::new(false).await;
    let process = rig.launch(rig.first).await;
    rig.engine.close_client(process).await.unwrap();
    assert_eq!(*rig.processes.killed.lock().unwrap(), [process]);
    // The mock records every close; only the user's stop is also a kill.
    assert_eq!(*rig.processes.closed.lock().unwrap(), [process]);
}

#[tokio::test]
async fn the_watchers_own_close_still_asks_the_window_first() {
    let mut rig = Rig::new(false).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.close_disconnected_after = Some(std::time::Duration::from_secs(60));
    rig.engine.set_settings(settings).await.unwrap();
    let process = rig.launch(rig.first).await;
    let lost = "[FLog::Network] Disconnection Notification. Reason: 277";
    rig.log(&[JOINING, JOINED, lost]);
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(*rig.processes.closed.lock().unwrap(), [process]);
    assert!(rig.processes.killed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_rotated_client_is_stopped_at_once_too() {
    let mut rig = Rig::new(true).await;
    let process = rig.launch(rig.first).await;
    rig.engine.run_timed_switches();
    rig.engine
        .set_group_switch("Default", true, 1)
        .await
        .unwrap();
    assert!(rig.engine.switch_now("Default").await.is_ok());
    assert_eq!(*rig.processes.killed.lock().unwrap(), [process]);
}
