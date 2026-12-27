use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;
use ram_core::instance::{ConnectionState, ProcessKey, RelaunchPolicy};
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockProcesses};
use ram_core::roblox::Game;
use ram_core::traits::{ClientLauncher, LaunchRequest, ProcessSample, SingletonGuard};
use ram_core::{BrowserTrackerId, JoinTarget, LaunchError, LaunchStage, PlaceId, VaultError};
use time::macros::datetime;

use super::*;

const NOW: OffsetDateTime = datetime!(2026-12-27 12:00 UTC);

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

/// Starts fake processes in the shared process table.
struct FakeLauncher {
    processes: Arc<MockProcesses>,
    launched: Mutex<Vec<(AccountId, BrowserTrackerId)>>,
}

#[async_trait]
impl ClientLauncher for FakeLauncher {
    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        let mut launched = self.launched.lock().unwrap();
        launched.push((request.account, request.tracker));
        let number = launched.len() as u32;
        let key = ProcessKey {
            pid: number,
            started: number.into(),
        };
        self.processes.running.lock().unwrap().push(ProcessSample {
            key,
            memory_bytes: 1 << 30,
            cpu_percent: 1.0,
            window_title: Some("Roblox".into()),
            is_tray: false,
        });
        Ok(Some(key))
    }
}

struct Rig {
    engine: Arc<Engine>,
    api: Arc<MockApi>,
    launcher: Arc<FakeLauncher>,
    guard: Arc<MockGuard>,
    processes: Arc<MockProcesses>,
    logs: tempfile::TempDir,
    events: broadcast::Receiver<Event>,
    first: AccountId,
    second: AccountId,
}

fn place(id: u64) -> JoinTarget {
    JoinTarget::Place { place: PlaceId(id) }
}

fn minutes(count: i64) -> OffsetDateTime {
    NOW + Duration::minutes(count)
}

impl Rig {
    async fn new(multi: bool) -> Self {
        let api = MockApi::default()
            .with_user("FAKE-COOKIE-1", 1, "fake_one")
            .with_user("FAKE-COOKIE-2", 2, "fake_two");
        api.games.lock().unwrap().push(Game {
            place: PlaceId(1234),
            universe: None,
            name: "Fake Game".into(),
            creator: None,
            playing: None,
        });
        let api = Arc::new(api);
        let processes = Arc::new(MockProcesses::default());
        let launcher = Arc::new(FakeLauncher {
            processes: processes.clone(),
            launched: Mutex::default(),
        });
        let guard = Arc::new(MockGuard::default());
        let logs = tempfile::tempdir().unwrap();
        let engine = Engine::with_clients(
            Store::new(Arc::new(MemoryVault::default())),
            api.clone(),
            Arc::new(NoImporter),
            ClientParts {
                launcher: launcher.clone(),
                guard: guard.clone(),
                processes: processes.clone(),
                log_folder: logs.path().to_owned(),
            },
        );
        engine.unlock(VaultKey::WindowsUser).await.unwrap();
        let first = engine.add_by_cookie("FAKE-COOKIE-1".into()).await.unwrap();
        let second = engine.add_by_cookie("FAKE-COOKIE-2".into()).await.unwrap();
        let mut settings = engine.settings().unwrap();
        settings.launch.delay = std::time::Duration::ZERO;
        settings.launch.multi_instance = multi;
        settings.launch.multi_instance_risk_accepted = multi;
        // The tests scan by hand.
        settings.watch.scan_interval = std::time::Duration::from_secs(3600);
        settings.watch.ignore_existing = false;
        engine.set_settings(settings).await.unwrap();
        let events = engine.events();
        Self {
            engine,
            api,
            launcher,
            guard,
            processes,
            logs,
            events,
            first,
            second,
        }
    }

    /// Waits until the account's launch has ended, one way or the other.
    async fn outcome(&mut self, account: AccountId) -> LaunchStage {
        let wait = async {
            loop {
                if let Event::Launch { account: id, stage } = self.events.recv().await.unwrap()
                    && id == account
                    && stage.is_final()
                {
                    return stage;
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), wait)
            .await
            .unwrap()
    }

    async fn launch(&mut self, account: AccountId) -> ProcessKey {
        self.engine.launch(vec![(account, place(1234))]).unwrap();
        match self.outcome(account).await {
            LaunchStage::Started {
                process: Some(process),
            } => process,
            other => panic!("{other:?}"),
        }
    }

    async fn relaunch_policy(&self, account: AccountId, max_attempts: u32) {
        let policy = RelaunchPolicy {
            enabled: true,
            max_attempts,
            ..RelaunchPolicy::default()
        };
        self.engine
            .edit_account(account, |a| a.relaunch = policy)
            .await
            .unwrap();
    }

    fn kill(&self, process: ProcessKey) {
        let mut running = self.processes.running.lock().unwrap();
        running.retain(|sample| sample.key != process);
    }

    fn launches(&self) -> usize {
        self.launcher.launched.lock().unwrap().len()
    }

    /// Writes a client log. `{T}` in a line stands for the timestamp fields.
    fn log(&self, lines: &[&str]) {
        let stamp = "2026-12-27T11:50:00.000Z,1.000000,1a2b,6";
        let tracker = self.launcher.launched.lock().unwrap().last().unwrap().1;
        let mut text =
            format!("{stamp} [FLog::LogWin32BTId] placeholder websiteBTId is {tracker}\n");
        for line in lines {
            text.push_str(&format!("{stamp} {line}\n"));
        }
        let name = "0.700.0.7000000_20261227T115000Z_Player_AB12C_last.log";
        std::fs::write(self.logs.path().join(name), text).unwrap();
    }

    fn notices(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.events.try_recv().ok())
            .filter_map(|event| match event {
                Event::Notice { message, .. } => Some(message),
                _ => None,
            })
            .collect()
    }
}

const JOINING: &str = "[FLog::Output] ! Joining game \
    '00000000-0000-4000-8000-000000000001' place 1234 at 192.0.2.1";
const JOINED: &str = "[FLog::Network] Replicator created: 0000";

#[tokio::test]
async fn a_launch_is_recorded() {
    let mut rig = Rig::new(false).await;
    rig.launch(rig.first).await;
    let recorded = async {
        while rig.engine.accounts().unwrap()[0].last_used.is_none() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), recorded)
        .await
        .unwrap();
    let recent = rig.engine.recent().unwrap();
    assert_eq!(recent[0].name, "Fake Game");
}

#[tokio::test]
async fn several_at_once_need_multi_instance() {
    let rig = Rig::new(false).await;
    let jobs = vec![(rig.first, place(1)), (rig.second, place(2))];
    assert!(matches!(
        rig.engine.launch(jobs.clone()),
        Err(EngineError::Launch(LaunchError::Unsupported(_)))
    ));
    assert_eq!(rig.launches(), 0);
    assert!(!rig.guard.is_held());

    let mut rig = Rig::new(true).await;
    assert!(rig.guard.is_held());
    let jobs = vec![(rig.first, place(1)), (rig.second, place(2))];
    assert_eq!(rig.engine.launch(jobs).unwrap(), 2);
    rig.outcome(rig.second).await;
    assert_eq!(rig.launches(), 2);
}

#[tokio::test]
async fn multi_instance_needs_the_accepted_notice() {
    let rig = Rig::new(true).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.launch.multi_instance_risk_accepted = false;
    rig.engine.set_settings(settings).await.unwrap();
    assert!(!rig.guard.is_held());
}

#[tokio::test]
async fn nothing_starts_while_roblox_holds_its_lock() {
    let mut rig = Rig::new(true).await;
    rig.guard.release();
    *rig.guard.held_by_roblox.lock().unwrap() = true;
    rig.engine.launch(vec![(rig.first, place(1))]).unwrap();
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Failed { .. }
    ));
    assert_eq!(rig.launches(), 0);
}

#[tokio::test]
async fn one_expired_account_does_not_stop_the_next() {
    let mut rig = Rig::new(true).await;
    rig.api.users.lock().unwrap().remove("FAKE-COOKIE-1");
    let jobs = vec![(rig.first, place(1)), (rig.second, place(2))];
    rig.engine.launch(jobs).unwrap();
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Failed { .. }
    ));
    assert!(matches!(
        rig.outcome(rig.second).await,
        LaunchStage::Started { .. }
    ));
}

#[tokio::test]
async fn launching_again_closes_the_accounts_own_client_only() {
    let mut rig = Rig::new(true).await;
    let old = rig.launch(rig.first).await;
    let other = rig.launch(rig.second).await;
    rig.launch(rig.first).await;
    assert_eq!(*rig.processes.closed.lock().unwrap(), [old]);
    let running = rig.processes.running.lock().unwrap();
    assert!(running.iter().any(|sample| sample.key == other));
}

#[tokio::test]
async fn the_log_gives_the_dashboard_its_state() {
    let mut rig = Rig::new(false).await;
    rig.launch(rig.first).await;
    rig.log(&[JOINING, JOINED]);
    rig.engine.scan(NOW).await.unwrap();
    let instances = rig.engine.instances().unwrap();
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].account, Some(rig.first));
    assert_eq!(instances[0].connection, ConnectionState::InGame);
    assert_eq!(instances[0].place, Some(PlaceId(1234)));
}

#[tokio::test]
async fn a_long_disconnect_closes_the_client() {
    let mut rig = Rig::new(false).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.close_disconnected_after = Some(std::time::Duration::from_secs(60));
    rig.engine.set_settings(settings).await.unwrap();
    let process = rig.launch(rig.first).await;
    let lost = "[FLog::Network] Disconnection Notification. Reason: 277";
    rig.log(&[JOINING, JOINED, lost]);
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(*rig.processes.closed.lock().unwrap(), [process]);
}

#[tokio::test]
async fn a_crashing_game_is_relaunched_until_the_limit() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 2).await;
    let mut process = rig.launch(rig.first).await;
    for attempt in 0..2 {
        rig.kill(process);
        rig.engine.scan(minutes(attempt * 10)).await.unwrap();
        assert_eq!(rig.launches(), 1 + attempt as usize, "cooldown ignored");
        rig.engine.scan(minutes(attempt * 10 + 5)).await.unwrap();
        let LaunchStage::Started {
            process: Some(next),
        } = rig.outcome(rig.first).await
        else {
            panic!("not relaunched");
        };
        process = next;
    }
    rig.kill(process);
    for minute in 30..40 {
        rig.engine.scan(minutes(minute)).await.unwrap();
    }
    assert_eq!(rig.launches(), 3);
    let told = rig.notices();
    let told = told.iter().filter(|m| m.contains("Relaunching stopped"));
    assert_eq!(told.count(), 1);
}

#[tokio::test]
async fn a_client_the_user_closed_stays_closed() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 5).await;
    let process = rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.close_client(process).await.unwrap();
    for minute in 1..20 {
        rig.engine.scan(minutes(minute)).await.unwrap();
    }
    tokio::task::yield_now().await;
    assert_eq!(rig.launches(), 1);
    assert!(rig.engine.instances().unwrap().is_empty());
}

#[tokio::test]
async fn without_multi_instance_two_accounts_do_not_fight() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 5).await;
    rig.relaunch_policy(rig.second, 5).await;
    let replaced = rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.launch(rig.second).await;
    // Roblox closes the first client when the second starts.
    rig.kill(replaced);
    for minute in 1..20 {
        rig.engine.scan(minutes(minute)).await.unwrap();
    }
    tokio::task::yield_now().await;
    assert_eq!(rig.launches(), 2);
}
