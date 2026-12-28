//! The memory check, against a scanner that reads nothing.

use ram_core::StateKind;
use ram_core::account::DEFAULT_GROUP;
use ram_core::memory::Marker;
use ram_core::mock::MockScanner;

use super::*;

/// A rig with both accounts running and a scanner.
async fn running(on: bool) -> (Rig, Arc<MockScanner>, [ProcessKey; 2]) {
    let mut rig = Rig::new(true).await;
    let scanner = Arc::new(MockScanner::default());
    assert!(rig.engine.set_scanner(scanner.clone()));
    let mut settings = rig.engine.settings().unwrap();
    settings.memory.enabled = on;
    settings.memory.notice_accepted = on;
    rig.engine.set_settings(settings).await.unwrap();
    let keys = [rig.launch(rig.first).await, rig.launch(rig.second).await];
    rig.engine.scan(NOW).await.unwrap();
    rig.notices();
    (rig, scanner, keys)
}

fn state(rig: &Rig, id: AccountId) -> StateKind {
    let accounts = rig.engine.accounts().unwrap();
    accounts.iter().find(|a| a.id == id).unwrap().state.kind
}

#[tokio::test]
async fn nothing_is_read_while_it_is_off() {
    let (rig, scanner, keys) = running(false).await;
    scanner
        .found
        .lock()
        .unwrap()
        .insert(keys[0], Marker::Banned);
    rig.engine.scan_memory().await.unwrap();
    // The switch alone is not the accepted notice.
    let mut settings = rig.engine.settings().unwrap();
    settings.memory.enabled = true;
    rig.engine.set_settings(settings).await.unwrap();
    rig.engine.scan_memory().await.unwrap();
    assert!(scanner.scanned.lock().unwrap().is_empty());
    assert!(rig.processes.closed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_clients_of_known_accounts_are_read_and_each_goes_on_where_it_was() {
    let (rig, scanner, keys) = running(true).await;
    // One Suigin did not start.
    let stranger = ProcessKey {
        pid: 90,
        started: 90,
    };
    rig.processes.running.lock().unwrap().push(ProcessSample {
        key: stranger,
        memory_bytes: 1,
        cpu_percent: 0.0,
        window_title: None,
        is_tray: false,
        responding: Some(true),
    });
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan_memory().await.unwrap();
    rig.engine.scan_memory().await.unwrap();
    let scanned = scanner.scanned.lock().unwrap().clone();
    assert_eq!(
        scanned,
        [(keys[0], 0), (keys[1], 0), (keys[0], 1), (keys[1], 1)]
    );
}

#[tokio::test]
async fn a_marker_closes_once_marks_the_account_and_stops_the_schedule() {
    for (marker, kind) in [
        (Marker::Banned, StateKind::Moderated),
        (Marker::Challenge, StateKind::NeedsSecurityCheck),
        (Marker::Custom, StateKind::Ok),
    ] {
        let (mut rig, scanner, keys) = running(true).await;
        rig.relaunch_policy(rig.first, 3).await;
        rig.engine
            .change(|data| {
                let switch = data.schedules.switch_mut(DEFAULT_GROUP);
                switch.enabled = true;
            })
            .await
            .unwrap();
        rig.notices();
        scanner.found.lock().unwrap().insert(keys[0], marker);
        rig.engine.scan_memory().await.unwrap();
        rig.engine.scan(minutes(1)).await.unwrap();
        rig.engine.scan_memory().await.unwrap();
        rig.engine.scan(minutes(30)).await.unwrap();

        assert_eq!(
            *rig.processes.closed.lock().unwrap(),
            [keys[0]],
            "{marker:?}"
        );
        assert_eq!(state(&rig, rig.first), kind);
        assert_eq!(state(&rig, rig.second), StateKind::Ok);
        assert_eq!(rig.launches(), 2, "started again after {marker:?}");
        let schedules = rig.engine.schedules().unwrap();
        let switch = schedules.switch(DEFAULT_GROUP).unwrap();
        assert!(!switch.enabled && switch.stopped.is_some(), "{marker:?}");
        let said = std::iter::from_fn(|| rig.events.try_recv().ok()).filter(|event| {
            matches!(event, Event::MemoryMarker { account, marker: m }
                if *account == rig.first && *m == marker)
        });
        assert_eq!(said.count(), 1);
    }
}

#[tokio::test]
async fn a_refusal_to_read_is_said_once_and_nothing_is_concluded() {
    let (mut rig, scanner, _) = running(true).await;
    *scanner.denied.lock().unwrap() = true;
    rig.engine.scan_memory().await.unwrap();
    rig.engine.scan_memory().await.unwrap();
    let said = rig.notices();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("not checked"), "{said:?}");
    assert!(rig.processes.closed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_account_left_out_is_never_read() {
    let (rig, scanner, keys) = running(true).await;
    rig.engine
        .edit_account(rig.first, |a| a.watch.skip_memory_scan = true)
        .await
        .unwrap();
    scanner
        .found
        .lock()
        .unwrap()
        .insert(keys[0], Marker::Banned);
    rig.engine.scan_memory().await.unwrap();
    assert_eq!(*scanner.scanned.lock().unwrap(), [(keys[1], 0)]);
    assert!(rig.processes.closed.lock().unwrap().is_empty());
}
