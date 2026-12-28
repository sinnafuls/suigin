//! Script files, goals and what they do to the timed switch.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ram_core::WatchError;
use ram_core::scripts::{Heartbeat, HostControl, StatsRead};
use ram_core::settings::Settings;

use super::*;

struct NoHosts;

impl HostControl for NoHosts {
    fn running(&self, _: &Path) -> Result<bool, WatchError> {
        Ok(false)
    }
    fn start(&self, _: &Path) -> Result<(), WatchError> {
        panic!("nothing asked to start a host")
    }
    fn stop(&self, _: &Path) -> Result<(), WatchError> {
        panic!("nothing asked to stop a host")
    }
}

const GOAL: &str = r#"{"at_least":{"level":10},"required":["godhuman"]}"#;

/// The turns with an approved host folder.
struct Scripted {
    turns: Turns,
    root: tempfile::TempDir,
}

impl Scripted {
    async fn new() -> Self {
        let turns = Turns::new().await;
        let root = tempfile::tempdir().unwrap();
        for folder in ["autoexec", "workspace"] {
            std::fs::create_dir(root.path().join(folder)).unwrap();
        }
        let engine = &turns.rig.engine;
        engine.scripts_with(PathBuf::new(), Arc::new(NoHosts));
        let host = engine
            .check_host(root.path().to_owned(), None)
            .await
            .unwrap();
        engine.approve_host(host).await.unwrap();
        let mut settings = engine.settings().unwrap();
        settings.scripts.heartbeat = true;
        engine.set_settings(settings).await.unwrap();
        Self { turns, root }
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.root.path().join("workspace").join(name), text).unwrap();
    }

    /// Two writes with a scan after each, so that one write is seen.
    async fn stats(&mut self, fields: &str) {
        for tick in [1, 2] {
            let text = format!(r#"{{"game":"1",{fields},"time":"{tick}"}}"#);
            self.write("fake_one.stats.json", &text);
            self.turns.scan(10).await;
        }
    }

    async fn goal(&self, text: &str) {
        let owner = ListOwner::Group("Default".to_owned());
        let saved = self.turns.rig.engine.set_goal(owner, text, true).await;
        saved.unwrap().unwrap();
    }

    fn done(&self) -> bool {
        self.turns.rig.engine.accounts().unwrap()[0].state.kind == StateKind::Done
    }

    fn says(&self) -> ram_core::scripts::AccountScripts {
        let status = self.turns.rig.engine.script_status();
        status.accounts[&self.turns.rig.first].clone()
    }
}

const MET: &str = r#""values":{"level":10},"flags":{"godhuman":true}"#;

#[tokio::test]
async fn a_met_goal_marks_the_account_done_and_switches() {
    let mut scripted = Scripted::new().await;
    scripted.goal(GOAL).await;
    scripted.stats(MET).await;
    assert!(
        scripted
            .root
            .path()
            .join("autoexec/suigin-heartbeat.lua")
            .is_file()
    );
    assert_eq!(scripted.says().stats, StatsRead::Fresh);
    assert!(scripted.done());
    let second = scripted.turns.rig.second;
    scripted.turns.rig.outcome(second).await;
    assert_eq!(scripted.turns.closed(), 1);
    assert_eq!(
        scripted.turns.launched(),
        [scripted.turns.rig.first, second]
    );
}

#[tokio::test]
async fn a_missing_field_leaves_the_account_as_it_is() {
    let mut scripted = Scripted::new().await;
    scripted.goal(GOAL).await;
    scripted.stats(r#""values":{"level":99},"flags":{}"#).await;
    assert!(!scripted.done());
    assert_eq!(scripted.says().goal.as_deref(), Some("Not met: godhuman"));
    assert_eq!(scripted.turns.closed(), 0);
}

#[tokio::test]
async fn a_stale_heartbeat_closes_nothing() {
    let mut scripted = Scripted::new().await;
    let beat = r#"{"playerName":"fake_one","time":"2001-01-01T00:00:00Z"}"#;
    scripted.write("fake_one.heartbeat.json", beat);
    scripted.write("stranger.heartbeat.json", beat);
    for _ in 0..3 {
        scripted.turns.scan(STEP).await;
    }
    assert_eq!(scripted.says().heartbeat, Heartbeat::Stale);
    assert_eq!(scripted.turns.rig.engine.script_status().accounts.len(), 1);
    assert_eq!(scripted.turns.closed(), 0);
    assert_eq!(scripted.turns.launched().len(), 1);
}

#[tokio::test]
async fn with_nobody_to_switch_to_the_client_stays_and_it_is_said_once() {
    let mut scripted = Scripted::new().await;
    scripted.goal(GOAL).await;
    scripted
        .turns
        .set_state(scripted.turns.rig.second, StateKind::Done)
        .await;
    scripted.turns.rig.notices();
    scripted.stats(MET).await;
    for _ in 0..3 {
        scripted.turns.scan(STEP).await;
    }
    let said = scripted.turns.rig.notices();
    let not_switched = said.iter().filter(|n| n.contains("was not switched"));
    assert_eq!(not_switched.count(), 1, "{said:?}");
    assert_eq!(scripted.turns.closed(), 0);
}

#[derive(Default)]
struct Endpoint {
    met: AtomicBool,
    asked: AtomicUsize,
}

#[async_trait]
impl Notifier for Endpoint {
    fn toast(&self, _: &str, _: &str) {}
    async fn webhook(&self, _: &SecretString, _: &str) -> bool {
        false
    }
    async fn condition(&self, _: &SecretString, body: &str) -> Option<bool> {
        assert_eq!(body, r#"{"user_id":1}"#);
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.met.load(Ordering::SeqCst).then_some(true)
    }
}

#[tokio::test]
async fn an_endpoint_that_fails_is_not_met_and_said_once() {
    let mut scripted = Scripted::new().await;
    let endpoint = Arc::new(Endpoint::default());
    scripted.turns.rig.engine.notify_with(endpoint.clone());
    scripted
        .turns
        .rig
        .engine
        .set_condition_endpoint(Some("https://example.com/FAKE".into()))
        .await
        .unwrap();
    scripted.goal(r#"{"ask_endpoint":true}"#).await;
    scripted.turns.rig.notices();
    let mut said = Vec::new();
    for asked in 1..=3 {
        scripted.turns.scan(STEP).await;
        while endpoint.asked.load(Ordering::SeqCst) < asked {
            tokio::task::yield_now().await;
        }
        tokio::task::yield_now().await;
        said.extend(scripted.turns.rig.notices());
    }
    let failed = said.iter().filter(|n| n.contains("no usable answer"));
    assert_eq!(failed.count(), 1, "{said:?}");
    assert!(!said.iter().any(|n| n.contains("FAKE")));
    assert!(!scripted.done());

    endpoint.met.store(true, Ordering::SeqCst);
    scripted.turns.scan(STEP).await;
    let done = async {
        while !scripted.done() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Span::from_secs(5), done)
        .await
        .unwrap();
}

#[tokio::test]
async fn settings_from_elsewhere_approve_nothing() {
    let scripted = Scripted::new().await;
    let mut settings = scripted.turns.rig.engine.settings().unwrap();
    settings.scripts.stats = true;
    settings.scripts.tracker.url = "https://example.com/t".to_owned();
    settings.scripts.tracker.accepted_url = Some("https://example.com/t".to_owned());
    settings.scripts.game_change = settings.scripts.tracker.clone();
    settings.leave_risky_off();
    let left = settings.scripts;
    assert!(left.hosts.is_empty() && !left.heartbeat && !left.stats);
    assert_eq!(
        (left.tracker.active(), left.game_change.active()),
        (None, None)
    );
    assert_eq!(Settings::default().scripts, Default::default());
}

#[tokio::test]
async fn a_settings_save_cannot_undo_or_add_a_host_and_removal_clears_it() {
    let scripted = Scripted::new().await;
    let engine = &scripted.turns.rig.engine;
    let approved = engine.settings().unwrap().scripts.hosts;
    let mut stale = engine.settings().unwrap();
    stale.scripts.hosts.clear();
    engine.set_settings(stale).await.unwrap();
    assert_eq!(engine.settings().unwrap().scripts.hosts, approved);

    engine.sync_scripts().await.unwrap();
    let script = scripted.root.path().join("autoexec/suigin-heartbeat.lua");
    assert!(script.is_file());
    engine.remove_host(scripted.root.path()).await.unwrap();
    assert!(!script.exists());
    let mut forged = engine.settings().unwrap();
    forged.scripts.hosts = approved;
    engine.set_settings(forged).await.unwrap();
    assert!(engine.settings().unwrap().scripts.hosts.is_empty());
}
