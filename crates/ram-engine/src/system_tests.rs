//! Window size, titles, CPU limits, sound, the client in front and the status
//! post, against fakes.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use ram_core::clock::FakeClock;
use ram_core::instance::{ProcessKey, WindowRect};
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockProcesses};
use ram_core::system::{ClientOverride, GridOrder, WindowSize};
use ram_core::traits::{ClientLauncher, LaunchRequest, ProcessSample};
use ram_core::tuning::{AudioSession, ClientTuning, Cpu};
use ram_core::{JoinTarget, LaunchError, LaunchStage, PlaceId, VaultError, WatchError};
use ram_watch::layout::Spread;
use time::macros::datetime;

use super::*;
use crate::status_post::Poster;

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

const WINDOW: WindowRect = WindowRect {
    x: 100,
    y: 100,
    width: 800,
    height: 600,
};

#[derive(Default)]
struct Launcher {
    processes: Arc<MockProcesses>,
    count: Mutex<u32>,
    settled: Mutex<Vec<bool>>,
    caps: Mutex<Vec<Option<u16>>>,
}

#[async_trait]
impl ClientLauncher for Launcher {
    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        self.caps.lock().unwrap().push(request.fps_cap);
        let mut count = self.count.lock().unwrap();
        *count += 1;
        let key = ProcessKey {
            pid: *count,
            started: (*count).into(),
        };
        self.processes.running.lock().unwrap().push(ProcessSample {
            key,
            memory_bytes: 1 << 30,
            cpu_percent: 1.0,
            window_title: Some("Roblox".into()),
            is_tray: false,
            responding: Some(true),
        });
        self.processes.windows.lock().unwrap().insert(key, WINDOW);
        Ok(Some(key))
    }

    fn settle(&self, clients_running: bool) {
        self.settled.lock().unwrap().push(clients_running);
    }
}

#[derive(Default)]
struct Tuning {
    processes: Arc<MockProcesses>,
    titles_set: Mutex<usize>,
    cpu_calls: Mutex<Vec<(u32, Vec<u32>)>>,
    sessions: Mutex<Vec<AudioSession>>,
    mutes: Mutex<Vec<(u32, bool)>>,
    apps: Mutex<HashSet<String>>,
    front: Mutex<Option<u32>>,
    /// Every `window_buttons` call that changed a window.
    buttons: Mutex<Vec<(u32, bool)>>,
    hidden: Mutex<HashSet<u32>>,
    broken: Mutex<bool>,
    times: Mutex<(u64, u64)>,
}

impl Tuning {
    fn check(&self) -> Result<(), WatchError> {
        if *self.broken.lock().unwrap() {
            Err(WatchError::AccessDenied)
        } else {
            Ok(())
        }
    }

    fn session(&self, pid: u32, muted: bool) {
        self.sessions.lock().unwrap().push(AudioSession {
            pid,
            id: format!("session-{pid}"),
            app: "roblox".into(),
            muted,
        });
    }

    fn muted(&self, pid: u32) -> bool {
        let sessions = self.sessions.lock().unwrap();
        sessions.iter().find(|s| s.pid == pid).unwrap().muted
    }

    fn set_muted(&self, pid: u32, muted: bool) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.iter_mut().find(|s| s.pid == pid).unwrap().muted = muted;
    }
}

impl ClientTuning for Tuning {
    fn window_buttons(&self, process: ProcessKey, shown: bool) -> Result<bool, WatchError> {
        self.check()?;
        let mut hidden = self.hidden.lock().unwrap();
        let changed = if shown {
            hidden.remove(&process.pid)
        } else {
            hidden.insert(process.pid)
        };
        if changed {
            self.buttons.lock().unwrap().push((process.pid, shown));
        }
        Ok(changed)
    }
    fn cpus(&self) -> Result<Vec<Cpu>, WatchError> {
        // Four cores of two.
        Ok((0..8)
            .map(|i| Cpu {
                id: 100 + i,
                core: i / 2,
            })
            .collect())
    }
    fn limit_cpus(&self, process: ProcessKey, ids: &[u32]) -> Result<(), WatchError> {
        self.cpu_calls
            .lock()
            .unwrap()
            .push((process.pid, ids.to_vec()));
        self.check()
    }
    fn audio(&self, pids: &[u32]) -> Result<Vec<AudioSession>, WatchError> {
        self.check()?;
        let sessions = self.sessions.lock().unwrap();
        Ok(sessions
            .iter()
            .filter(|s| pids.contains(&s.pid))
            .cloned()
            .collect())
    }
    fn set_mute(&self, session: &AudioSession, muted: bool) -> Result<(), WatchError> {
        self.mutes.lock().unwrap().push((session.pid, muted));
        self.set_muted(session.pid, muted);
        Ok(())
    }
    fn muted_apps(&self) -> HashSet<String> {
        self.apps.lock().unwrap().clone()
    }
    fn remember_muted(&self, apps: &HashSet<String>) {
        self.apps.lock().unwrap().clone_from(apps);
    }
    fn set_title(&self, process: ProcessKey, title: &str) -> Result<(), WatchError> {
        *self.titles_set.lock().unwrap() += 1;
        let mut running = self.processes.running.lock().unwrap();
        let sample = running
            .iter_mut()
            .find(|s| s.key == process)
            .ok_or(WatchError::Gone)?;
        sample.window_title = Some(title.to_owned());
        Ok(())
    }
    fn foreground(&self) -> Option<u32> {
        *self.front.lock().unwrap()
    }
    fn pc_times(&self) -> Result<(u64, u64), WatchError> {
        Ok(*self.times.lock().unwrap())
    }
}

#[derive(Default)]
struct Posts {
    sent: Mutex<Vec<String>>,
    failing: Mutex<bool>,
}

#[async_trait]
impl Notifier for Posts {
    fn toast(&self, _: &str, _: &str) {}
    async fn webhook(&self, _: &SecretString, text: &str) -> bool {
        self.sent.lock().unwrap().push(text.to_owned());
        !*self.failing.lock().unwrap()
    }
}

struct Rig {
    engine: Arc<Engine>,
    processes: Arc<MockProcesses>,
    launcher: Arc<Launcher>,
    tuning: Arc<Tuning>,
    clock: Arc<FakeClock>,
    events: broadcast::Receiver<Event>,
    accounts: Vec<AccountId>,
}

impl Rig {
    async fn new() -> Self {
        let api = MockApi::default()
            .with_user("FAKE-COOKIE-1", 1, "fake_one")
            .with_user("FAKE-COOKIE-2", 2, "fake_two");
        let processes = Arc::new(MockProcesses::default());
        let launcher = Arc::new(Launcher {
            processes: processes.clone(),
            ..Launcher::default()
        });
        let tuning = Arc::new(Tuning {
            processes: processes.clone(),
            ..Tuning::default()
        });
        let clock = Arc::new(FakeClock::new(datetime!(2026-12-27 12:00 UTC)));
        // No background scan: the tests scan by hand.
        let engine = Engine::build_timed(
            Store::new(Arc::new(MemoryVault::default())),
            Arc::new(api),
            Arc::new(NoImporter),
            Some(ClientParts {
                launcher: launcher.clone(),
                guard: Arc::new(MockGuard::default()),
                processes: processes.clone(),
                log_folder: std::env::temp_dir().join("suigin-no-logs"),
            }),
            clock.clone(),
        );
        engine.tune_with(tuning.clone());
        engine.unlock(VaultKey::WindowsUser).await.unwrap();
        let mut accounts = Vec::new();
        for number in 1..=2 {
            let cookie = format!("FAKE-COOKIE-{number}");
            accounts.push(engine.add_by_cookie(cookie.into()).await.unwrap());
        }
        let events = engine.events();
        let rig = Self {
            engine,
            processes,
            launcher,
            tuning,
            clock,
            events,
            accounts,
        };
        rig.change(|s| {
            s.launch.delay = Duration::ZERO;
            s.launch.multi_instance = true;
            s.launch.multi_instance_risk_accepted = true;
            s.watch.ignore_existing = false;
        })
        .await;
        rig
    }

    async fn change(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.engine.settings().unwrap();
        change(&mut settings);
        self.engine.set_settings(settings).await.unwrap();
    }

    async fn launch(&mut self, at: usize) -> ProcessKey {
        let account = self.accounts[at];
        let target = JoinTarget::Place { place: PlaceId(1) };
        self.engine.launch(vec![(account, target)]).unwrap();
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
        match tokio::time::timeout(Duration::from_secs(5), wait)
            .await
            .unwrap()
        {
            LaunchStage::Started {
                process: Some(process),
            } => process,
            other => panic!("{other:?}"),
        }
    }

    async fn scan(&self) {
        self.engine.scan(self.clock.now()).await.unwrap();
    }

    fn title(&self, process: ProcessKey) -> String {
        let running = self.processes.running.lock().unwrap();
        let sample = running.iter().find(|s| s.key == process).unwrap();
        sample.window_title.clone().unwrap().replace('\u{2063}', "")
    }

    fn rect(&self, process: ProcessKey) -> WindowRect {
        self.processes.windows.lock().unwrap()[&process]
    }

    fn put(&self, process: ProcessKey, rect: WindowRect) {
        self.processes.windows.lock().unwrap().insert(process, rect);
    }

    fn notices(&mut self) -> usize {
        std::iter::from_fn(|| self.events.try_recv().ok())
            .filter(|e| matches!(e, Event::Notice { .. }))
            .count()
    }

    fn kill_all(&self) {
        self.processes.running.lock().unwrap().clear();
    }
}

#[tokio::test]
async fn a_new_window_gets_the_fixed_size_once() {
    let mut rig = Rig::new().await;
    rig.change(|s| {
        s.system.window_size = Some(WindowSize {
            width: 640,
            height: 480,
        });
    })
    .await;
    let client = rig.launch(0).await;
    rig.scan().await;
    let sized = WindowRect {
        width: 640,
        height: 480,
        ..WINDOW
    };
    assert_eq!(rig.rect(client), sized);
    // What the user does afterwards stands.
    rig.put(client, WINDOW);
    rig.scan().await;
    assert_eq!(rig.rect(client), WINDOW);
}

#[tokio::test]
async fn a_saved_position_and_a_minimised_window_are_not_resized() {
    let mut rig = Rig::new().await;
    rig.change(|s| {
        s.system.window_size = Some(WindowSize {
            width: 640,
            height: 480,
        });
    })
    .await;
    let saved = WindowRect { x: 7, ..WINDOW };
    rig.engine
        .edit_account(rig.accounts[0], |a| a.window = Some(saved))
        .await
        .unwrap();
    let first = rig.launch(0).await;
    let second = rig.launch(1).await;
    let minimised = WindowRect {
        x: -32000,
        y: -32000,
        ..WINDOW
    };
    rig.put(second, minimised);
    rig.scan().await;
    rig.scan().await;
    assert_eq!(rig.rect(first), saved);
    assert_eq!(rig.rect(second), minimised);
}

#[tokio::test]
async fn the_name_in_a_title_does_not_break_the_title_rule() {
    let mut rig = Rig::new().await;
    rig.change(|s| {
        s.system.name_in_title = true;
        s.watch.close_unless_title = Some("Roblox".into());
    })
    .await;
    let client = rig.launch(0).await;
    rig.scan().await;
    assert_eq!(rig.title(client), "Roblox - fake_one");
    rig.scan().await;
    rig.scan().await;
    assert!(rig.processes.closed.lock().unwrap().is_empty());
    assert_eq!(*rig.tuning.titles_set.lock().unwrap(), 1);

    // Hidden usernames: the alias, or nothing.
    rig.change(|s| s.general.hide_usernames = true).await;
    rig.scan().await;
    assert_eq!(rig.title(client), "Roblox");
    rig.engine
        .edit_account(rig.accounts[0], |a| a.alias = "Main".into())
        .await
        .unwrap();
    rig.scan().await;
    assert_eq!(rig.title(client), "Roblox - Main");

    rig.change(|s| s.system.name_in_title = false).await;
    rig.scan().await;
    assert_eq!(rig.title(client), "Roblox");
}

#[tokio::test]
async fn cpu_limits_are_spread_set_once_and_lifted() {
    let mut rig = Rig::new().await;
    rig.change(|s| s.system.cpu_limit = Some(2)).await;
    let first = rig.launch(0).await;
    let second = rig.launch(1).await;
    rig.scan().await;
    rig.scan().await;
    let mut calls = rig.tuning.cpu_calls.lock().unwrap().clone();
    calls.sort();
    assert_eq!(calls.len(), 2);
    // Two cores each, and no processor twice.
    let ids: HashSet<u32> = calls.iter().flat_map(|c| c.1.clone()).collect();
    assert_eq!(ids, HashSet::from([100, 102, 104, 106]));

    rig.change(|s| s.system.cpu_limit = None).await;
    rig.scan().await;
    let lifted = &rig.tuning.cpu_calls.lock().unwrap()[2..];
    assert_eq!(lifted.len(), 2);
    assert!(lifted.iter().all(|c| c.1.is_empty()));
    assert!(
        [first.pid, second.pid]
            .iter()
            .all(|p| lifted.iter().any(|c| c.0 == *p))
    );
}

/// Both accounts in a group "Farm" that splits the processors.
async fn splitting(rig: &mut Rig) {
    for id in [rig.accounts[0], rig.accounts[1]] {
        rig.engine
            .edit_account(id, |a| a.group = "Farm".into())
            .await
            .unwrap();
    }
    let config = ram_core::groups::GroupConfig {
        group: "Farm".into(),
        default_place: Some(PlaceId(1)),
        split_processors: true,
        ..Default::default()
    };
    rig.engine.save_group_config(config).await.unwrap();
    rig.engine.launch_group("Farm").unwrap();
    let mut started = 0;
    while started < 2 {
        let next = tokio::time::timeout(Duration::from_secs(5), rig.events.recv());
        if let Event::Launch {
            stage: LaunchStage::Started { .. },
            ..
        } = next.await.unwrap().unwrap()
        {
            started += 1;
        }
    }
    rig.scan().await;
    rig.scan().await;
}

#[tokio::test]
async fn a_group_split_gives_each_client_an_equal_share_of_the_processors() {
    let mut rig = Rig::new().await;
    splitting(&mut rig).await;
    let calls = rig.tuning.cpu_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2, "{calls:?}");
    // Eight logical processors shared by two: four each, none in both.
    for (_, ids) in &calls {
        assert_eq!(ids.len(), 4, "{calls:?}");
    }
    let all: HashSet<u32> = calls.iter().flat_map(|c| c.1.clone()).collect();
    assert_eq!(all.len(), 8, "{calls:?}");
    assert!(all.is_subset(&(100..108).collect()));
}

#[tokio::test]
async fn an_accounts_own_limit_wins_over_the_groups_split() {
    let mut rig = Rig::new().await;
    rig.engine
        .edit_account(rig.accounts[0], |a| a.client.cpu_limit = Some(2))
        .await
        .unwrap();
    splitting(&mut rig).await;
    let mut calls = rig.tuning.cpu_calls.lock().unwrap().clone();
    calls.sort_by_key(|c| c.1.len());
    // The first keeps its own two; the second splits the processors alone,
    // which is all of them, so no limit for it.
    assert_eq!(calls.iter().map(|c| c.1.len()).collect::<Vec<_>>(), [0, 2]);
    assert_eq!(calls[0].0, 2, "the second client runs on every processor");
    assert_eq!(calls[1].0, 1, "the first keeps its own limit");
}

#[tokio::test]
async fn a_group_that_does_not_split_leaves_the_processors_alone() {
    let mut rig = Rig::new().await;
    for id in [rig.accounts[0], rig.accounts[1]] {
        rig.engine
            .edit_account(id, |a| a.group = "Farm".into())
            .await
            .unwrap();
    }
    let config = ram_core::groups::GroupConfig {
        group: "Farm".into(),
        default_place: Some(PlaceId(1)),
        ..Default::default()
    };
    rig.engine.save_group_config(config).await.unwrap();
    rig.engine.launch_group("Farm").unwrap();
    let mut started = 0;
    while started < 2 {
        let next = tokio::time::timeout(Duration::from_secs(5), rig.events.recv());
        if matches!(
            next.await.unwrap().unwrap(),
            Event::Launch {
                stage: LaunchStage::Started { .. },
                ..
            }
        ) {
            started += 1;
        }
    }
    rig.scan().await;
    assert!(rig.tuning.cpu_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refused_limit_gives_one_notice() {
    let mut rig = Rig::new().await;
    rig.change(|s| s.system.cpu_limit = Some(2)).await;
    *rig.tuning.broken.lock().unwrap() = true;
    rig.launch(0).await;
    rig.launch(1).await;
    rig.notices();
    rig.scan().await;
    rig.scan().await;
    assert_eq!(rig.notices(), 1);
}

#[tokio::test]
async fn a_client_is_muted_once_and_unmuted_when_switched_off() {
    let mut rig = Rig::new().await;
    rig.change(|s| s.system.mute = true).await;
    let client = rig.launch(0).await;
    // No sound yet: it comes at a later scan.
    rig.scan().await;
    assert!(rig.tuning.mutes.lock().unwrap().is_empty());
    rig.tuning.session(client.pid, false);
    rig.scan().await;
    assert!(rig.tuning.muted(client.pid));
    assert!(rig.tuning.apps.lock().unwrap().contains("roblox"));

    // Unmuted in the Windows mixer: left alone.
    rig.tuning.set_muted(client.pid, false);
    rig.scan().await;
    assert!(!rig.tuning.muted(client.pid));

    rig.tuning.set_muted(client.pid, true);
    rig.change(|s| s.system.mute = false).await;
    rig.scan().await;
    assert!(!rig.tuning.muted(client.pid));
    assert!(rig.tuning.apps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_mute_windows_remembers_is_undone_for_the_next_client() {
    let mut rig = Rig::new().await;
    rig.tuning.apps.lock().unwrap().insert("roblox".into());
    let client = rig.launch(0).await;
    rig.tuning.session(client.pid, true);
    rig.scan().await;
    assert!(!rig.tuning.muted(client.pid));
    assert!(rig.tuning.apps.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_account_can_go_its_own_way_and_a_user_mute_stays() {
    let mut rig = Rig::new().await;
    rig.change(|s| s.system.mute = true).await;
    rig.engine
        .edit_account(rig.accounts[0], |a| {
            a.client = ClientOverride {
                mute: Some(false),
                ..ClientOverride::default()
            };
        })
        .await
        .unwrap();
    let client = rig.launch(0).await;
    // Muted by the user, never by us.
    rig.tuning.session(client.pid, true);
    rig.scan().await;
    assert!(rig.tuning.muted(client.pid));
    assert!(rig.tuning.mutes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_a_tracked_client_in_front_is_closed() {
    let mut rig = Rig::new().await;
    let client = rig.launch(0).await;
    rig.scan().await;
    for front in [None, Some(999)] {
        *rig.tuning.front.lock().unwrap() = front;
        rig.engine.close_foreground_client().await.unwrap();
    }
    assert!(rig.processes.closed.lock().unwrap().is_empty());
    *rig.tuning.front.lock().unwrap() = Some(client.pid);
    rig.engine.close_foreground_client().await.unwrap();
    assert_eq!(*rig.processes.closed.lock().unwrap(), [client]);
}

#[tokio::test]
async fn the_status_is_posted_when_due_and_changed() {
    let mut rig = Rig::new().await;
    let url = "https://discord.com/api/webhooks/1/FAKE";
    rig.engine
        .set_discord_webhook(Some(url.into()))
        .await
        .unwrap();
    rig.change(|s| s.system.status_every = Some(5)).await;
    let posts = Posts::default();
    let mut poster = Poster::default();
    let minute = Duration::from_secs(60);
    let post = async |rig: &Rig, poster: &mut Poster, minutes: u32| {
        rig.clock.advance(minute * minutes);
        rig.tuning.times.lock().unwrap().0 += 50;
        rig.tuning.times.lock().unwrap().1 += 100;
        rig.engine.post_status(&posts, poster).await;
    };
    let sent = || posts.sent.lock().unwrap().len();

    post(&rig, &mut poster, 0).await;
    assert_eq!(sent(), 0);
    post(&rig, &mut poster, 4).await;
    assert_eq!(sent(), 0);
    post(&rig, &mut poster, 1).await;
    assert_eq!(sent(), 1);
    let text = posts.sent.lock().unwrap()[0].clone();
    assert!(
        text.contains("CPU 50 %") && text.contains("0 clients running"),
        "{text}"
    );
    assert!(!text.contains("fake_"), "{text}");
    // Nothing new.
    post(&rig, &mut poster, 5).await;
    assert_eq!(sent(), 1);

    rig.launch(0).await;
    rig.scan().await;
    rig.notices();
    *posts.failing.lock().unwrap() = true;
    post(&rig, &mut poster, 5).await;
    assert_eq!(sent(), 2);
    // Backed off: not after 5 minutes, only after 10.
    post(&rig, &mut poster, 5).await;
    assert_eq!(sent(), 2);
    post(&rig, &mut poster, 5).await;
    assert_eq!(sent(), 3);
    assert_eq!(rig.notices(), 1);
}

#[tokio::test]
async fn the_launcher_hears_when_no_client_runs() {
    let mut rig = Rig::new().await;
    rig.launch(0).await;
    rig.scan().await;
    rig.kill_all();
    rig.scan().await;
    assert_eq!(*rig.launcher.settled.lock().unwrap(), [true, false]);
}

#[tokio::test]
async fn a_user_mute_stays_and_switching_on_again_mutes_again() {
    let mut rig = Rig::new().await;
    rig.change(|s| s.system.mute = true).await;
    rig.engine
        .edit_account(rig.accounts[1], |a| a.client.mute = Some(false))
        .await
        .unwrap();
    let muted = rig.launch(0).await;
    let heard = rig.launch(1).await;
    rig.tuning.session(muted.pid, false);
    rig.tuning.session(heard.pid, false);
    rig.scan().await;
    assert!(rig.tuning.muted(muted.pid) && !rig.tuning.muted(heard.pid));
    // The user mutes the other one while ours is muted.
    rig.tuning.set_muted(heard.pid, true);
    rig.scan().await;
    rig.scan().await;
    assert!(rig.tuning.muted(heard.pid));

    rig.change(|s| s.system.mute = false).await;
    rig.scan().await;
    assert!(!rig.tuning.muted(muted.pid));
    rig.change(|s| s.system.mute = true).await;
    rig.scan().await;
    assert!(rig.tuning.muted(muted.pid));
}

#[tokio::test]
async fn the_grid_is_filled_in_the_chosen_order() {
    let mut rig = Rig::new().await;
    for (at, alias) in [(0, "Zed"), (1, "Amy")] {
        rig.engine
            .edit_account(rig.accounts[at], |a| a.alias = alias.into())
            .await
            .unwrap();
    }
    let zed = rig.launch(0).await;
    let amy = rig.launch(1).await;
    rig.scan().await;
    for (order, amy_first) in [
        (GridOrder::Started, false),
        (GridOrder::Manual, false),
        (GridOrder::Name, true),
        (GridOrder::LastUsed, true),
    ] {
        rig.change(|s| s.system.order = order).await;
        rig.engine.arrange_windows(Spread::All).await.unwrap();
        assert_eq!(rig.rect(amy).x < rig.rect(zed).x, amy_first, "{order:?}");
    }
}

#[tokio::test]
async fn buttons_are_taken_away_while_asked_and_put_back_after() {
    let mut rig = Rig::new().await;
    let first = rig.launch(0).await;
    rig.scan().await;
    assert!(rig.tuning.buttons.lock().unwrap().is_empty());
    rig.change(|s| s.system.hide_window_buttons = true).await;
    rig.scan().await;
    rig.scan().await;
    // Full screen brought them back: taken away again.
    rig.tuning.hidden.lock().unwrap().clear();
    rig.scan().await;
    rig.change(|s| s.system.hide_window_buttons = false).await;
    rig.scan().await;
    rig.scan().await;
    let calls = rig.tuning.buttons.lock().unwrap().clone();
    let pid = first.pid;
    assert_eq!(calls, [(pid, false), (pid, false), (pid, true)]);
}
