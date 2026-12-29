//! When Roblox's local files are cleaned.

use ram_core::privacy::{CleanOutcome, CleanPending, PrivacySettings};

use super::*;

const TRAY: ProcessKey = ProcessKey {
    pid: 900,
    started: 900,
};

impl Rig {
    async fn private(&self, change: impl FnOnce(&mut PrivacySettings)) {
        let mut settings = self.engine.settings().unwrap();
        settings.privacy.enabled = true;
        settings.privacy.notice_accepted = true;
        change(&mut settings.privacy);
        self.engine.set_settings(settings).await.unwrap();
    }

    fn cleans(&self) -> Vec<bool> {
        self.launcher.cleans.lock().unwrap().clone()
    }

    fn tray(&self) {
        self.processes.running.lock().unwrap().push(ProcessSample {
            key: TRAY,
            memory_bytes: 1 << 20,
            cpu_percent: 0.0,
            window_title: None,
            is_tray: true,
            responding: None,
        });
    }

    fn pending(&self) -> Option<CleanPending> {
        self.engine.privacy_status().pending
    }
}

#[tokio::test]
async fn nothing_is_cleaned_while_the_setting_is_off() {
    let mut rig = Rig::new(false).await;
    let client = rig.launch(rig.first).await;
    rig.kill(client);
    rig.engine.scan(NOW).await.unwrap();
    assert!(rig.engine.clean_now().await.is_err());
    // On without the notice is still off.
    rig.private(|p| p.notice_accepted = false).await;
    rig.engine.scan(NOW).await.unwrap();
    assert!(rig.cleans().is_empty());
}

#[tokio::test]
async fn it_cleans_at_the_start_before_a_launch_and_after_the_last_client() {
    let mut rig = Rig::new(true).await;
    rig.private(|_| {}).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(rig.cleans(), [false], "once");

    let first = rig.launch(rig.first).await;
    assert_eq!(rig.cleans().len(), 2);
    // Never under the client of another account.
    let second = rig.launch(rig.second).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.kill(first);
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(rig.cleans().len(), 2);
    assert_eq!(rig.pending(), Some(CleanPending::ClientOpen));
    let asked = rig.engine.clean_now().await.unwrap();
    assert_eq!(asked, CleanOutcome::ClientOpen);

    rig.kill(second);
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(rig.cleans().len(), 3);
    assert_eq!(rig.pending(), None);
    assert!(rig.engine.privacy_status().last.is_some());
}

#[tokio::test]
async fn the_tray_process_is_waited_for_and_named_once() {
    let mut rig = Rig::new(false).await;
    rig.tray();
    rig.private(|_| {}).await;
    rig.notices();
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    assert!(rig.cleans().is_empty());
    assert_eq!(rig.pending(), Some(CleanPending::TrayOpen));
    assert_eq!(rig.notices().len(), 1);
    // It does not stop a launch, and it is not closed.
    rig.launch(rig.first).await;
    assert!(rig.cleans().is_empty());
    let running = rig.processes.running.lock().unwrap().clone();
    assert!(running.iter().any(|p| p.key == TRAY));
}

#[tokio::test]
async fn the_tray_process_is_closed_only_when_allowed_and_alone() {
    let mut rig = Rig::new(false).await;
    let client = rig.launch(rig.first).await;
    rig.tray();
    rig.private(|p| p.close_tray = true).await;
    rig.kill(client);
    rig.engine.scan(NOW).await.unwrap();
    assert!(rig.cleans().is_empty(), "its own notice is needed");

    let client = rig.launch(rig.first).await;
    rig.private(|p| p.close_tray_accepted = true).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.clean_now().await.unwrap();
    assert_eq!(rig.processes.running.lock().unwrap().len(), 2);

    rig.kill(client);
    rig.engine.scan(NOW).await.unwrap();
    assert!(rig.processes.running.lock().unwrap().is_empty());
    assert_eq!(rig.cleans().len(), 1);
}

#[tokio::test]
async fn a_tray_process_that_took_over_a_launch_is_never_closed() {
    for title in [Some("Roblox".to_owned()), None] {
        let mut rig = Rig::new(true).await;
        let client = rig.launch(rig.first).await;
        rig.log(&[JOINING, JOINED]);
        rig.engine.scan(NOW).await.unwrap();
        for sample in rig.processes.running.lock().unwrap().iter_mut() {
            sample.is_tray = true;
            sample.window_title = title.clone();
        }
        rig.private(|p| {
            p.close_tray = true;
            p.close_tray_accepted = true;
        })
        .await;
        rig.engine.scan(NOW).await.unwrap();
        let asked = rig.engine.clean_now().await.unwrap();
        assert_eq!(asked, CleanOutcome::ClientOpen, "{title:?}");
        rig.launch(rig.second).await;
        assert!(rig.cleans().is_empty(), "{title:?}");
        let running = rig.processes.running.lock().unwrap();
        assert!(running.iter().any(|p| p.key == client), "{title:?}");
    }
}

#[tokio::test]
async fn a_failed_cleanup_is_said_and_does_not_stop_the_launch() {
    let mut rig = Rig::new(false).await;
    rig.launcher.clean_fails.store(true, Ordering::SeqCst);
    rig.private(|p| p.reset_install_ids = true).await;
    rig.notices();
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(rig.cleans(), [true], "not again at once");
    assert_eq!(rig.pending(), Some(CleanPending::Failed));
    assert!(rig.engine.privacy_status().last.is_none());
    assert_eq!(rig.notices().len(), 1);
    rig.launch(rig.first).await;
}
