//! Remote commands leave protected accounts alone.

use ram_core::instance::ProcessKey;
use ram_core::mock::{MockGuard, MockLauncher, MockProcesses};
use ram_core::traits::ProcessSample;

use super::*;

#[tokio::test]
async fn removing_leaves_a_protected_account() {
    let rig = Rig::new(&EVERY_SCOPE, false).await;
    let id = rig.engine.accounts().unwrap()[0].id;
    rig.engine
        .edit_account(id, |a| {
            a.protected = true;
            a.state.kind = ram_core::StateKind::Moderated;
        })
        .await
        .unwrap();
    for (action, users) in [
        ("clear_restricted_cookies", vec![]),
        ("delete_cookie", vec![1]),
    ] {
        let reply = rig.ask(action, Value::Null, &users).await;
        assert_eq!(reply.status, Status::Ok, "{action}: {}", reply.detail);
        assert_eq!(reply.detail["removed"], 0, "{action}");
    }
    assert_eq!(rig.engine.accounts().unwrap().len(), 1);
}

/// A rig whose launcher works, with the client it starts.
async fn with_clients() -> (Rig, Arc<MockProcesses>) {
    let processes = Arc::new(MockProcesses::default());
    // The one the mock launcher says it started.
    processes.running.lock().unwrap().push(ProcessSample {
        key: ProcessKey { pid: 1, started: 1 },
        memory_bytes: 1 << 30,
        cpu_percent: 3.0,
        window_title: Some("Roblox".into()),
        is_tray: false,
        responding: Some(true),
    });
    let parts = ram_engine::ClientParts {
        launcher: Arc::new(MockLauncher::default()),
        guard: Arc::new(MockGuard::default()),
        processes: processes.clone(),
        log_folder: std::env::temp_dir().join("suigin-no-such-logs"),
    };
    (
        Rig::build(&EVERY_SCOPE, false, Some(parts)).await,
        processes,
    )
}

#[tokio::test(start_paused = true)]
async fn quitting_leaves_the_launch_of_a_protected_account() {
    for protected in [true, false] {
        let (rig, _) = with_clients().await;
        let id = rig.engine.accounts().unwrap()[0].id;
        rig.engine
            .edit_account(id, |a| a.protected = protected)
            .await
            .unwrap();
        let target = JoinTarget::Place { place: PlaceId(1) };
        rig.engine.launch(vec![(id, target)]).unwrap();
        let reply = rig.ask("quit_roblox", Value::Null, &[]).await;
        assert_eq!(reply.status, Status::Ok, "{}", reply.detail);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let stage = rig.engine.launch_stages().unwrap().remove(&id);
        let cancelled = matches!(stage, Some(ram_core::LaunchStage::Cancelled));
        assert_eq!(cancelled, !protected, "{stage:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn quitting_leaves_a_protected_client_open() {
    let (rig, processes) = with_clients().await;
    let id = rig.engine.accounts().unwrap()[0].id;
    let mut events = rig.engine.events();
    let target = JoinTarget::Place { place: PlaceId(1) };
    rig.engine.launch(vec![(id, target)]).unwrap();
    while !matches!(
        events.recv().await.unwrap(),
        ram_core::Event::Instance { instance } if instance.account == Some(id)
    ) {}
    rig.engine
        .edit_account(id, |a| a.protected = true)
        .await
        .unwrap();
    assert_eq!(rig.engine.instances().unwrap().len(), 1);
    let reply = rig.ask("quit_roblox", Value::Null, &[]).await;
    assert_eq!(reply.detail["closed"], 0, "{}", reply.detail);
    assert!(processes.closed.lock().unwrap().is_empty());
}
