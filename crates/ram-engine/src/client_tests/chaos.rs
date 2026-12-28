//! Accounts that vanish, clients that die at once, clocks and reused PIDs.

use super::*;

impl Rig {
    async fn scan(&self, now: OffsetDateTime) {
        self.engine.scan(now).await.unwrap();
    }

    fn running(&self) -> usize {
        self.processes.running.lock().unwrap().len()
    }

    /// Gives queued launches every chance to run.
    async fn idle(&self) {
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
    }
}

#[tokio::test]
async fn removing_a_queued_account_starts_nothing() {
    let mut rig = Rig::new(false).await;
    rig.engine.set_queue_paused(true).unwrap();
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    rig.engine.remove_accounts(&[rig.first]).await.unwrap();
    rig.engine.set_queue_paused(false).unwrap();

    assert_eq!(rig.outcome(rig.first).await, LaunchStage::Cancelled);
    assert_eq!(rig.launches(), 0);
}

#[tokio::test]
async fn removing_an_account_while_its_relaunch_waits_starts_nothing() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 3).await;
    let process = rig.launch(rig.first).await;
    rig.scan(NOW).await;
    rig.kill(process);
    rig.scan(NOW).await;
    assert_eq!(rig.engine.relaunches().unwrap().len(), 1);

    rig.engine.remove_accounts(&[rig.first]).await.unwrap();
    rig.scan(minutes(5)).await;
    rig.idle().await;

    assert!(rig.engine.relaunches().unwrap().is_empty());
    assert_eq!(rig.launches(), 1);
}

#[tokio::test]
async fn removing_an_account_with_a_running_client_leaves_the_client_alone() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 3).await;
    let process = rig.launch(rig.first).await;
    rig.scan(NOW).await;
    rig.engine.remove_accounts(&[rig.first]).await.unwrap();
    rig.scan(minutes(1)).await;
    assert_eq!(rig.running(), 1);

    rig.kill(process);
    rig.scan(minutes(2)).await;
    rig.scan(minutes(5)).await;
    rig.idle().await;

    assert!(rig.engine.instances().unwrap().is_empty());
    assert_eq!(rig.launches(), 1);
}

#[tokio::test]
async fn a_client_that_dies_at_once_is_relaunched_only_to_the_limit() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 2).await;
    let mut process = rig.launch(rig.first).await;
    let mut now = NOW;
    for _ in 0..2 {
        // Gone before it was ever seen by a scan.
        rig.kill(process);
        rig.scan(now).await;
        now += Duration::minutes(5);
        rig.scan(now).await;
        process = match rig.outcome(rig.first).await {
            LaunchStage::Started {
                process: Some(process),
            } => process,
            other => panic!("{other:?}"),
        };
    }
    rig.kill(process);
    for step in 0..5 {
        rig.scan(now + Duration::minutes(step * 5)).await;
    }
    rig.idle().await;

    assert_eq!(rig.launches(), 3);
    let stopped = |m: &&String| m.contains("Relaunching stopped");
    assert_eq!(rig.notices().iter().filter(stopped).count(), 1);
}

#[tokio::test]
async fn a_clock_that_jumps_back_relaunches_nothing_early() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 3).await;
    let process = rig.launch(rig.first).await;
    rig.scan(NOW).await;
    rig.kill(process);
    rig.scan(NOW).await;

    for now in [minutes(-60), minutes(-24 * 60), NOW] {
        rig.scan(now).await;
    }
    rig.idle().await;
    assert_eq!(rig.launches(), 1);

    rig.scan(minutes(2)).await;
    rig.outcome(rig.first).await;
    assert_eq!(rig.launches(), 2);
}

#[tokio::test]
async fn a_reused_pid_is_not_mistaken_for_the_old_client() {
    let mut rig = Rig::new(false).await;
    let old = rig.launch(rig.first).await;
    rig.scan(NOW).await;
    // Windows gives the same PID to another client before the next scan.
    let new = ProcessKey {
        pid: old.pid,
        started: old.started + 1,
    };
    rig.processes.running.lock().unwrap()[0].key = new;
    rig.scan(NOW).await;

    let seen = rig.engine.instances().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!((seen[0].process, seen[0].account), (new, None));
    assert!(rig.engine.close_client(old).await.is_ok());
    assert_eq!(rig.running(), 1);
}

impl Rig {
    async fn multi_off(&self) {
        let mut settings = self.engine.settings().unwrap();
        settings.launch.multi_instance = false;
        self.engine.set_settings(settings).await.unwrap();
    }
}

#[tokio::test]
async fn switching_multi_instance_off_mid_queue_stops_the_extra_launches() {
    let mut rig = Rig::new(true).await;
    rig.engine.set_queue_paused(true).unwrap();
    let jobs = vec![(rig.first, place(1)), (rig.second, place(2))];
    rig.engine.launch(jobs).unwrap();
    rig.multi_off().await;
    rig.engine.set_queue_paused(false).unwrap();

    let refused = LaunchStage::failed(LaunchError::NeedsMultiInstance.explain());
    assert_eq!(rig.outcome(rig.second).await, refused);
    assert_eq!(rig.launches(), 1);
}

#[tokio::test]
async fn a_queued_relaunch_gives_way_once_multi_instance_is_off() {
    let mut rig = Rig::new(true).await;
    rig.relaunch_policy(rig.first, 3).await;
    let process = rig.launch(rig.first).await;
    rig.launch(rig.second).await;
    rig.scan(NOW).await;
    rig.kill(process);
    rig.scan(NOW).await;
    rig.engine.set_queue_paused(true).unwrap();
    rig.scan(minutes(5)).await;
    rig.multi_off().await;
    rig.engine.set_queue_paused(false).unwrap();

    let refused = LaunchStage::failed(LaunchError::NeedsMultiInstance.explain());
    assert_eq!(rig.outcome(rig.first).await, refused);
    assert_eq!(rig.launches(), 2);
}

#[tokio::test]
async fn choosing_another_account_before_the_first_has_started_switches_to_it() {
    let mut rig = Rig::new(false).await;
    rig.engine.set_queue_paused(true).unwrap();
    rig.engine.launch(vec![(rig.first, place(1))]).unwrap();
    rig.engine.launch(vec![(rig.second, place(2))]).unwrap();
    rig.engine.set_queue_paused(false).unwrap();
    let last = rig.outcome(rig.second).await;
    assert!(matches!(last, LaunchStage::Started { .. }), "{last:?}");
    assert_eq!(rig.launches(), 2);
}

#[tokio::test]
async fn another_accounts_roblox_in_the_tray_does_not_stop_a_relaunch() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 3).await;
    let tray = rig.launch(rig.second).await;
    // Its log ties it to the account; without one the watcher skips it.
    rig.log(&[]);
    for sample in rig.processes.running.lock().unwrap().iter_mut() {
        sample.is_tray = sample.key == tray;
    }
    rig.scan(NOW).await;
    let process = rig.launch(rig.first).await;
    rig.scan(NOW).await;
    rig.kill(process);
    rig.scan(NOW).await;
    rig.scan(minutes(5)).await;
    let last = rig.outcome(rig.first).await;
    assert!(matches!(last, LaunchStage::Started { .. }), "{last:?}");
    assert_eq!(rig.launches(), 3);
}
