use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use ram_core::instance::{ConnectionState, ProcessKey, RelaunchPolicy, RelaunchStatus, WindowRect};
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockProcesses};
use ram_core::privacy::{CleanOutcome, CleanReport, FileClean, RobloxOpen};
use ram_core::roblox::{Game, GameServer};
use ram_core::traits::{ClientLauncher, LaunchRequest, ProcessSample, SingletonGuard};
use ram_core::{
    BrowserTrackerId, Explain, JobId, JoinTarget, LaunchError, LaunchStage, PlaceId, VaultError,
};
use time::macros::datetime;

use super::*;

mod account_scripts;
mod arrange;
mod ban;
mod challenges;
mod chaos;
mod client_path;
mod close_kinds;
mod finished;
mod fit;
mod group_performance;
mod group_rejoin;
mod helper;
mod history;
mod memory;
mod notices;
mod place_files;
mod power;
mod privacy;
mod protected;
mod reports;
mod rotation;
mod schedules;
mod server_pick;
mod servers;
mod states;
mod suspend;
mod unlocker;
mod watching;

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
    targets: Mutex<Vec<JoinTarget>>,
    /// Hands the launch to Windows, and no client ever shows up.
    lost: AtomicBool,
    /// Every cleanup, and whether install IDs were part of it.
    cleans: Mutex<Vec<bool>>,
    clean_fails: AtomicBool,
    /// The frame-rate cap each launch asked for.
    caps: Mutex<Vec<Option<u16>>>,
}

#[async_trait]
impl ClientLauncher for FakeLauncher {
    fn clean_traces(&self, install_ids: bool, open: &dyn Fn() -> RobloxOpen) -> CleanOutcome {
        match open() {
            RobloxOpen::Client => return CleanOutcome::ClientOpen,
            RobloxOpen::Tray => return CleanOutcome::TrayOpen,
            RobloxOpen::Nothing => {}
        }
        self.cleans.lock().unwrap().push(install_ids);
        let done = if self.clean_fails.load(Ordering::SeqCst) {
            FileClean::Failed
        } else {
            FileClean::Cleaned
        };
        CleanOutcome::Done(CleanReport {
            cookies: done,
            storage: done,
            removed: 1,
        })
    }

    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        let mut launched = self.launched.lock().unwrap();
        launched.push((request.account, request.tracker));
        self.targets.lock().unwrap().push(request.target);
        self.caps.lock().unwrap().push(request.fps_cap);
        if self.lost.load(Ordering::SeqCst) {
            return Ok(None);
        }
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
            responding: Some(true),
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
        Self::on(Arc::new(MemoryVault::default()), multi).await
    }

    /// A new start of the app over `vault`.
    async fn on(vault: Arc<MemoryVault>, multi: bool) -> Self {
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
            targets: Mutex::default(),
            lost: AtomicBool::new(false),
            cleans: Mutex::default(),
            clean_fails: AtomicBool::new(false),
            caps: Mutex::default(),
        });
        let guard = Arc::new(MockGuard::default());
        let logs = tempfile::tempdir().unwrap();
        // Not `with_clients`: its background scan would run between the steps of
        // a slow test. The tests scan by hand.
        let engine = Engine::build(
            Store::new(vault),
            api.clone(),
            Arc::new(NoImporter),
            Some(ClientParts {
                launcher: launcher.clone(),
                guard: guard.clone(),
                processes: processes.clone(),
                log_folder: logs.path().to_owned(),
            }),
        );
        engine.unlock(VaultKey::WindowsUser).await.unwrap();
        let first = engine.add_by_cookie("FAKE-COOKIE-1".into()).await.unwrap();
        let second = engine.add_by_cookie("FAKE-COOKIE-2".into()).await.unwrap();
        let mut settings = engine.settings().unwrap();
        settings.launch.delay = std::time::Duration::ZERO;
        settings.launch.multi_instance = multi;
        settings.launch.multi_instance_risk_accepted = multi;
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
        Err(EngineError::Launch(LaunchError::NeedsMultiInstance))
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
        assert_eq!(
            rig.engine.relaunches().unwrap(),
            [(
                rig.first,
                RelaunchStatus::Waiting {
                    attempt: attempt as u32 + 1,
                    limit: 2,
                    until: minutes(attempt * 10 + 1),
                }
            )]
        );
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
    let gave_up = (rig.first, RelaunchStatus::GaveUp { attempts: 2 });
    assert_eq!(rig.engine.relaunches().unwrap(), [gave_up]);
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

const CORNER: WindowRect = WindowRect {
    x: 100,
    y: 50,
    width: 800,
    height: 600,
};

#[tokio::test]
async fn a_group_starts_everyone_and_places_their_windows() {
    let mut rig = Rig::new(true).await;
    rig.engine.create_group("Evening").await.unwrap();
    let ids = [rig.first, rig.second];
    rig.engine.set_members("Evening", &ids, true).await.unwrap();
    let mut config = rig.engine.grouping().unwrap().config_or_default("Evening");
    config.places = [(rig.first, place(1)), (rig.second, place(2))].into();
    config.windows = [(rig.first, CORNER)].into();
    rig.engine.save_group_config(config).await.unwrap();
    assert_eq!(rig.engine.launch_group("Evening").unwrap(), 2);
    let LaunchStage::Started {
        process: Some(process),
    } = rig.outcome(rig.first).await
    else {
        panic!("not started");
    };
    rig.outcome(rig.second).await;
    rig.engine.scan(NOW).await.unwrap();
    let moved = |rig: &Rig| rig.processes.windows.lock().unwrap().clone();
    assert_eq!(moved(&rig), [(process, CORNER)].into());

    // Only once: the user may move it afterwards.
    let elsewhere = WindowRect { x: 0, ..CORNER };
    let set = |rect| rig.processes.windows.lock().unwrap().insert(process, rect);
    set(elsewhere);
    rig.engine.scan(minutes(1)).await.unwrap();
    assert_eq!(moved(&rig)[&process], elsewhere);

    let copy = rig.engine.group_from_running(" Copy ").await.unwrap();
    assert_eq!(copy, "Copy");
    let config = |name| rig.engine.grouping().unwrap().config_or_default(name);
    assert_eq!(config("Copy").places.len(), 2);
    assert_eq!(config("Copy").places[&rig.first], place(1));
    assert_eq!(config("Copy").windows, [(rig.first, elsewhere)].into());
    assert_eq!(rig.engine.save_group_windows("Evening").await.unwrap(), 1);
    assert_eq!(config("Evening").windows[&rig.first], elsewhere);

    rig.engine.remove_accounts(&[rig.first]).await.unwrap();
    assert_eq!(config("Copy").places.len(), 1);
}

#[tokio::test]
async fn groups_are_made_renamed_and_removed_without_losing_accounts() {
    let rig = Rig::new(true).await;
    let engine = &rig.engine;
    engine.create_group("Farm").await.unwrap();
    assert!(engine.create_group(" farm ").await.is_err());
    assert!(engine.create_group(" ").await.is_err());
    engine
        .set_members("Farm", &[rig.first], true)
        .await
        .unwrap();
    engine.set_group_switch("Farm", true, 5).await.unwrap();
    engine.rename_group("Farm", "Alts").await.unwrap();
    assert_eq!(engine.groups().unwrap(), ["Alts", "Default"]);
    assert!(engine.schedules().unwrap().switch("Alts").is_some());
    let groups = |at: usize| {
        let all = engine.accounts().unwrap();
        all[at].groups().map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(groups(0), ["Default", "Alts"]);
    assert!(matches!(
        engine.set_members("Farm", &[rig.first], true).await,
        Err(EngineError::NoSuchGroup)
    ));
    engine.remove_group("Alts").await.unwrap();
    assert!(engine.remove_group("Default").await.is_err());
    assert_eq!(engine.groups().unwrap(), ["Default"]);
    assert_eq!(engine.accounts().unwrap().len(), 2);
    assert_eq!(groups(0), ["Default"]);
}

#[tokio::test]
async fn a_window_is_remembered_once_it_rests() {
    let mut rig = Rig::new(false).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.remember_windows = true;
    rig.engine.set_settings(settings).await.unwrap();
    let process = rig.launch(rig.first).await;
    let set = |x| {
        let rect = WindowRect { x, ..CORNER };
        rig.processes.windows.lock().unwrap().insert(process, rect);
    };
    let saved = || rig.engine.accounts().unwrap()[0].window;
    set(1);
    rig.engine.scan(NOW).await.unwrap();
    set(2);
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(saved(), None);
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(saved(), Some(WindowRect { x: 2, ..CORNER }));
}

#[tokio::test]
async fn windows_are_tiled() {
    let mut rig = Rig::new(true).await;
    for account in [rig.first, rig.second] {
        let process = rig.launch(account).await;
        rig.processes
            .windows
            .lock()
            .unwrap()
            .insert(process, CORNER);
    }
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.arrange_windows(Spread::All).await.unwrap();
    let windows = rig.processes.windows.lock().unwrap();
    let mut left: Vec<_> = windows.values().map(|r| (r.x, r.width)).collect();
    left.sort_unstable();
    assert_eq!(left, [(0, 960), (960, 960)]);
}

#[tokio::test]
async fn a_server_with_room_is_chosen() {
    let mut rig = Rig::new(false).await;
    let server = |number, playing| GameServer {
        job: JobId(Uuid::from_u128(number)),
        playing,
        max_players: 10,
        ping_ms: None,
        fps: None,
        player_tokens: Vec::new(),
    };
    *rig.api.servers.lock().unwrap() =
        vec![server(1, 0), server(2, 10), server(3, 7), server(4, 4)];
    let mut settings = rig.engine.settings().unwrap();
    settings.launch.shuffle_server = true;
    settings.launch.shuffle_prefers_smallest = true;
    rig.engine.set_settings(settings).await.unwrap();
    rig.launch(rig.first).await;
    let chosen = JoinTarget::Server {
        place: PlaceId(1234),
        job: JobId(Uuid::from_u128(4)),
    };
    assert_eq!(*rig.launcher.targets.lock().unwrap(), [chosen]);

    // Nothing suitable: an ordinary join.
    rig.api.servers.lock().unwrap().clear();
    rig.launch(rig.first).await;
    assert_eq!(rig.launcher.targets.lock().unwrap()[1], place(1234));
}

#[derive(Default)]
struct FakeNotifier(Mutex<Vec<String>>);

#[async_trait]
impl Notifier for FakeNotifier {
    fn toast(&self, title: &str, body: &str) {
        self.0.lock().unwrap().push(format!("{title}: {body}"));
    }
    async fn webhook(&self, url: &SecretString, text: &str) -> bool {
        assert!(url.expose().starts_with("https://discord.com/"));
        self.0.lock().unwrap().push(format!("discord {text}"));
        false
    }
}

#[tokio::test]
async fn trouble_is_reported_once_and_a_wanted_exit_is_not() {
    let mut rig = Rig::new(false).await;
    let told = Arc::new(FakeNotifier::default());
    rig.engine.notify_with(told.clone());
    let bad = Some("https://example.com/FAKE".into());
    assert!(rig.engine.set_discord_webhook(bad).await.is_err());
    let good = Some("https://discord.com/api/webhooks/1/FAKE".into());
    rig.engine.set_discord_webhook(good).await.unwrap();
    let mut settings = rig.engine.settings().unwrap();
    settings.notifications.discord = true;
    rig.engine.set_settings(settings).await.unwrap();

    // Closed by the user: no news.
    let process = rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.close_client(process).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    // Crashed: news.
    let process = rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    // Expired, found twice: told once.
    rig.api.users.lock().unwrap().remove("FAKE-COOKIE-2");
    rig.engine.check_health(&[rig.second]).await.unwrap();
    rig.engine.check_health(&[rig.second]).await.unwrap();

    let all = async {
        while told.0.lock().unwrap().len() < 4 {
            tokio::task::yield_now().await;
        }
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), all)
        .await
        .unwrap();
    assert_eq!(
        *told.0.lock().unwrap(),
        [
            "fake_one: The client closed unexpectedly",
            "discord fake_one: The client closed unexpectedly",
            "fake_two: The session has expired. Sign in again.",
            "discord fake_two: The session has expired. Sign in again.",
        ]
    );
    let failed = rig.notices();
    assert!(failed.iter().any(|m| m.contains("Discord")));
}
