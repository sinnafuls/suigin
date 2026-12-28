//! The Running and Sessions pages, on fake clients.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use eframe::egui::{self, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ram_core::account::JoinTarget;
use ram_core::instance::{ProcessKey, RelaunchPolicy, WindowRect};
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockProcesses};
use ram_core::settings::{Session, SessionEntry};
use ram_core::traits::{
    ClientLauncher, ImportPreview, LaunchRequest, LegacyImporter, ProcessSample, Vault, VaultData,
    VaultKey,
};
use ram_core::{
    Account, AccountId, AccountRecord, LaunchError, PlaceId, SecretString, UserId, VaultError,
};
use ram_engine::{ClientParts, Engine, Store};
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::app::{App, Page, Phase, Platform};
use crate::theme;
use crate::view::{Layout, hotkey_text, place_words};

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &std::path::Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(
        &self,
        _: &std::path::Path,
        _: Option<&SecretString>,
    ) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

/// Starts fake processes in the shared process table.
struct FakeLauncher {
    processes: Arc<MockProcesses>,
    failures: Mutex<VecDeque<LaunchError>>,
    started: Mutex<u32>,
}

#[async_trait]
impl ClientLauncher for FakeLauncher {
    async fn launch(&self, _: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        if let Some(error) = self.failures.lock().unwrap().pop_front() {
            return Err(error);
        }
        let mut started = self.started.lock().unwrap();
        *started += 1;
        Ok(Some(add_process(&self.processes, *started)))
    }
}

/// Started long ago, so that the watch rules leave it alone.
fn add_process(processes: &MockProcesses, number: u32) -> ProcessKey {
    let key = ProcessKey {
        pid: number,
        started: number.into(),
    };
    processes.running.lock().unwrap().push(ProcessSample {
        key,
        memory_bytes: 1 << 30,
        cpu_percent: 3.0,
        window_title: Some("Roblox".into()),
        is_tray: false,
        responding: Some(true),
    });
    key
}

struct Rig {
    // Dropped before the runtime it uses.
    harness: Harness<'static, App>,
    engine: Arc<Engine>,
    launcher: Arc<FakeLauncher>,
    processes: Arc<MockProcesses>,
    vault: Arc<MemoryVault>,
    _logs: tempfile::TempDir,
    runtime: Runtime,
}

impl Rig {
    fn new(multi: bool) -> Self {
        let mut data = VaultData::default();
        let mut api = MockApi::default();
        for (user, name) in [(1u64, "zz_one"), (2, "zz_two"), (3, "zz_three")] {
            let cookie = format!("FAKE-COOKIE-{user}");
            api = api.with_user(&cookie, user, name);
            data.accounts.push(AccountRecord {
                account: Account {
                    user_id: UserId(user),
                    username: name.to_owned(),
                    saved_target: Some(JoinTarget::Place {
                        place: PlaceId(1234),
                    }),
                    ..Account::default()
                },
                cookie: Some(cookie.into()),
                password: None,
            });
        }
        data.settings.general.show_presence = false;
        data.settings.launch.delay = Duration::ZERO;
        data.settings.launch.multi_instance = multi;
        data.settings.launch.multi_instance_risk_accepted = multi;
        let vault = Arc::new(MemoryVault::default());
        vault.save(&data, &VaultKey::WindowsUser).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        let processes = Arc::new(MockProcesses::default());
        let launcher = Arc::new(FakeLauncher {
            processes: processes.clone(),
            failures: Mutex::default(),
            started: Mutex::default(),
        });
        let logs = tempfile::tempdir().unwrap();
        let engine = {
            let _inside = runtime.enter();
            Engine::with_clients(
                Store::new(vault.clone()),
                Arc::new(api),
                Arc::new(NoImporter),
                ClientParts {
                    launcher: launcher.clone(),
                    guard: Arc::new(MockGuard::default()),
                    processes: processes.clone(),
                    log_folder: logs.path().to_owned(),
                },
            )
        };
        let platform = Platform {
            clipboard: Box::new(|| None),
            pick_file: Arc::new(|| None),
            pick_cookie_file: Arc::new(|| None),
            browser: None,
            copy_secret: Arc::new(|_: &str| true),
            clear_secret: Arc::new(|_: &str| true),
            show_folder: Arc::new(|| {}),
        };
        let app = App::new(engine.clone(), runtime.handle().clone(), platform);
        let mut fonts = false;
        let harness = Harness::builder()
            .with_size(egui::vec2(1180.0, 720.0))
            .build_ui_state(
                move |ui, app: &mut App| {
                    if !std::mem::replace(&mut fonts, true) {
                        theme::install_fonts(ui.ctx());
                        return;
                    }
                    app.drain();
                    app.draw(ui);
                },
                app,
            );
        let mut rig = Self {
            harness,
            engine,
            launcher,
            processes,
            vault,
            _logs: logs,
            runtime,
        };
        rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
        rig
    }

    fn app(&mut self) -> &mut App {
        self.harness.state_mut()
    }

    fn turn(&mut self) {
        self.runtime.block_on(async {
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
        });
        self.harness.step();
    }

    fn wait(&mut self, done: impl Fn(&App) -> bool) {
        for _ in 0..3000 {
            self.turn();
            if done(self.harness.state()) {
                self.turn();
                self.turn();
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the app did not reach the expected state");
    }

    fn settle(&mut self) {
        self.turn();
        self.wait(|app| app.background.busy.load(Ordering::SeqCst) == 0);
    }

    /// Lets the engine scan until `done`.
    fn scan(&mut self, done: impl Fn(&App) -> bool) {
        for _ in 0..200 {
            self.runtime
                .block_on(tokio::time::advance(Duration::from_secs(3)));
            for _ in 0..3 {
                self.turn();
                std::thread::sleep(Duration::from_millis(1));
            }
            if done(self.harness.state()) {
                self.turn();
                return;
            }
        }
        panic!("the scans did not reach the expected state");
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.step();
        self.harness.step();
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.step();
        self.harness.step();
    }

    fn shows(&self, label: &str) -> bool {
        self.harness
            .query_all_by_label_contains(label)
            .next()
            .is_some()
    }

    fn id(&self, at: usize) -> AccountId {
        self.harness.state().accounts[at].id
    }

    fn launch(&mut self, accounts: &[usize]) {
        let target = JoinTarget::Place {
            place: PlaceId(1234),
        };
        let jobs = accounts
            .iter()
            .map(|&at| (self.id(at), target.clone()))
            .collect();
        {
            let _inside = self.runtime.enter();
            self.engine.launch(jobs).unwrap();
        }
        self.settle();
    }

    fn saved_sessions(&self) -> Vec<Session> {
        self.vault.open(&VaultKey::WindowsUser).unwrap().sessions
    }

    fn save_session(&mut self, name: &str, accounts: &[usize], hotkey: Option<&str>) -> Uuid {
        let session = Session {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            entries: accounts
                .iter()
                .map(|&at| SessionEntry {
                    account: self.id(at),
                    target: JoinTarget::Place {
                        place: PlaceId(1234),
                    },
                    window: None,
                    server: None,
                })
                .collect(),
            hotkey: hotkey.map(str::to_owned),
            pool: None,
            mode: Default::default(),
            rotation: Default::default(),
        };
        let id = session.id;
        self.runtime
            .block_on(self.engine.save_session(session))
            .unwrap();
        self.wait(|app| app.sessions.list.iter().any(|s| s.id == id));
        id
    }
}

#[test]
fn running_lists_every_client_and_close_all_asks_first() {
    let mut rig = Rig::new(true);
    rig.launch(&[0, 1]);
    // One that this app did not start.
    add_process(&rig.processes, 90);
    rig.app().open_page(Page::Running);
    rig.scan(|app| app.running.len() == 3);
    assert!(rig.shows("3 running"));
    assert!(rig.shows("Unknown account"));
    assert!(rig.shows("Started outside this app"));
    assert!(rig.shows("Show the window of zz_one"));
    assert!(rig.shows("Launch: zz_one"));

    rig.click("Close all");
    assert!(rig.shows("Close all 3 clients?"));
    rig.press(Modifiers::NONE, Key::Escape);
    rig.settle();
    assert!(rig.processes.closed.lock().unwrap().is_empty());

    rig.click("Close all");
    // The second is the one in the dialog.
    rig.harness
        .query_all_by_label("Close all")
        .last()
        .unwrap()
        .click();
    rig.harness.step();
    rig.settle();
    rig.wait(|app| app.background.busy.load(Ordering::SeqCst) == 0);
    assert_eq!(rig.processes.closed.lock().unwrap().len(), 3);
    rig.scan(|app| app.running.len() == 0);
    assert!(rig.shows("No Roblox client is running."));
}

#[test]
fn a_lost_client_waiting_for_a_relaunch_stays_in_the_table() {
    let mut rig = Rig::new(true);
    let id = rig.id(0);
    let policy = RelaunchPolicy {
        enabled: true,
        max_attempts: 3,
        cooldown: Duration::from_secs(3600),
        ..RelaunchPolicy::default()
    };
    rig.runtime
        .block_on(rig.engine.edit_account(id, |a| a.relaunch = policy))
        .unwrap();
    rig.launch(&[0]);
    rig.app().open_page(Page::Running);
    rig.scan(|app| app.running.len() == 1);
    rig.processes.running.lock().unwrap().clear();
    rig.scan(|app| app.running.len() == 0 && app.running.totals().disconnected == 1);
    assert!(rig.shows("Attempt 1 of 3 in"));
    assert!(rig.shows("Relaunch zz_one now"));
    assert!(!rig.shows("No Roblox client is running."));
    // It will come back by itself.
    assert_eq!(rig.app().running.totals().attention, 0);
}

#[test]
fn the_queue_shows_failures_retries_them_and_cancels() {
    let mut rig = Rig::new(true);
    rig.launcher
        .failures
        .lock()
        .unwrap()
        .push_back(LaunchError::ClientNotFound);
    rig.app().open_page(Page::Running);
    rig.launch(&[0, 1]);
    rig.scan(|app| app.running.len() == 1);
    assert!(rig.shows("1 of 2 started, 1 failed"));
    assert!(rig.shows("Failed"));
    rig.click("Retry failed");
    rig.scan(|app| app.running.len() == 2);
    assert!(rig.shows("2 of 2 started"));

    rig.click("Clear list");
    rig.app()
        .running
        .on_event(&ram_core::Event::QueuePaused { paused: false });
    assert!(!rig.shows("Launch queue"));
    rig.engine.set_queue_paused(true).unwrap();
    rig.wait(|app| app.running.stage_of(app.accounts[2].id).is_none());
    rig.launch(&[2]);
    rig.wait(|app| app.running.stage_of(app.accounts[2].id).is_some());
    assert!(rig.shows("Paused"));
    rig.click("Cancel the launch of zz_three");
    rig.wait(|app| {
        app.running.stage_of(app.accounts[2].id) == Some(&ram_core::LaunchStage::Cancelled)
    });
    assert!(rig.shows("Cancelled"));
    assert!(rig.shows("Resume"));
}

#[test]
fn a_session_is_made_named_given_accounts_and_deleted_after_asking() {
    let mut rig = Rig::new(true);
    rig.app().open_page(Page::Sessions);
    rig.turn();
    rig.click("Create a session");
    rig.settle();
    assert_eq!(rig.saved_sessions()[0].name, "Session 1");

    rig.app().sessions.draft.as_mut().unwrap().name = "  Evening  ".to_owned();
    rig.settle();
    assert_eq!(rig.saved_sessions()[0].name, "Evening");
    rig.app().sessions.draft.as_mut().unwrap().name = String::new();
    rig.settle();
    assert_eq!(rig.saved_sessions()[0].name, "Evening");

    rig.click("Add accounts");
    rig.click("zz_two");
    rig.click("Add 1 selected");
    rig.settle();
    let saved = rig.saved_sessions();
    assert_eq!(saved[0].entries.len(), 1);
    assert_eq!(saved[0].entries[0].account, rig.id(1));

    rig.click("Delete");
    assert!(rig.shows("Delete Evening?"));
    rig.press(Modifiers::NONE, Key::Escape);
    rig.settle();
    assert_eq!(rig.saved_sessions().len(), 1);
    rig.click("Delete");
    rig.harness
        .query_all_by_label("Delete")
        .last()
        .unwrap()
        .click();
    rig.harness.step();
    rig.settle();
    assert!(rig.saved_sessions().is_empty());
    assert!(rig.app().dialog.is_none());
    assert!(rig.shows("There are no sessions yet."));
}

#[test]
fn the_hotkey_field_records_keys_and_refuses_a_duplicate() {
    let mut rig = Rig::new(true);
    rig.save_session("First", &[0], Some("Ctrl+Alt+1"));
    let second = rig.save_session("Second", &[1], None);
    rig.app().open_page(Page::Sessions);
    rig.app().select_session(second);
    rig.turn();
    let field = "Hotkey: None. Press to record a new one";
    let held = Modifiers::CTRL | Modifiers::COMMAND | Modifiers::ALT;

    rig.click(field);
    assert!(rig.app().sessions.recording);
    rig.press(held, Key::Num1);
    rig.settle();
    assert!(rig.shows("Ctrl+Alt+1 already starts First."));
    assert_eq!(rig.app().sessions.draft.as_ref().unwrap().hotkey, None);

    rig.click(field);
    // Ctrl+2 would otherwise switch pages.
    rig.press(Modifiers::CTRL | Modifiers::COMMAND, Key::Num2);
    rig.settle();
    assert_eq!(rig.app().page, Page::Sessions);
    assert_eq!(rig.saved_sessions()[1].hotkey.as_deref(), Some("Ctrl+2"));

    rig.click("Hotkey: Ctrl 2. Press to record a new one");
    rig.press(Modifiers::NONE, Key::Delete);
    rig.settle();
    assert_eq!(rig.saved_sessions()[1].hotkey, None);
}

#[test]
fn starting_a_session_shows_each_account_and_what_failed() {
    let mut rig = Rig::new(true);
    let id = rig.save_session("Farm", &[0, 1], None);
    rig.launcher
        .failures
        .lock()
        .unwrap()
        .push_back(LaunchError::ClientNotFound);
    rig.app().open_page(Page::Sessions);
    rig.app().select_session(id);
    rig.turn();
    rig.click("Start Farm");
    rig.settle();
    rig.scan(|app| app.running.len() == 1);
    assert!(rig.shows("Started 1 of 2, 1 failed"));
    assert!(rig.shows("Launch: zz_one"));
    assert!(rig.shows("Launch: zz_two"));
    assert!(rig.shows("Retry all failed"));
}

#[test]
fn starting_without_multi_instance_points_to_the_setting() {
    let mut rig = Rig::new(false);
    let id = rig.save_session("Both", &[0, 1], None);
    rig.app().open_page(Page::Sessions);
    rig.app().select_session(id);
    rig.turn();
    rig.click("Start session");
    rig.settle();
    assert!(rig.shows("Only one client can run at a time"));
    assert!(rig.shows("Open settings"));
    assert_eq!(*rig.launcher.started.lock().unwrap(), 0);
}

#[test]
fn saved_and_grid_positions_appear_in_the_preview() {
    let mut rig = Rig::new(true);
    let id = rig.save_session("Tiles", &[0, 1], None);
    rig.app().open_page(Page::Sessions);
    rig.app().select_session(id);
    rig.wait(|app| !app.monitors.is_empty());
    assert!(rig.shows("2 without a saved position"));
    rig.app().sessions.layout = Layout::Grid;
    rig.turn();
    assert!(rig.shows("Window of zz_one"));
    assert!(rig.shows("moves the windows of all running clients"));
    rig.click("Save to this session");
    rig.settle();
    let windows: Vec<_> = rig.saved_sessions()[0]
        .entries
        .iter()
        .map(|e| e.window.unwrap())
        .collect();
    assert_eq!(windows[0].x, 0);
    assert_eq!(windows[1].x, 960);
}

#[test]
fn hotkeys_are_written_in_a_fixed_order() {
    let all = Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
    let text = |key, modifiers, win| hotkey_text(key, None, modifiers, win);
    assert_eq!(
        text(Key::A, all, true).as_deref(),
        Some("Ctrl+Alt+Shift+Win+A")
    );
    assert_eq!(
        text(Key::F24, Modifiers::NONE, false).as_deref(),
        Some("F24")
    );
    assert_eq!(text(Key::F25, Modifiers::CTRL, false), None);
    assert_eq!(text(Key::A, Modifiers::NONE, false), None);
    assert_eq!(text(Key::A, Modifiers::SHIFT, false), None);
    assert_eq!(text(Key::Space, Modifiers::CTRL, false), None);
    // Shift turns the digit into a symbol; the key's place still tells.
    assert_eq!(
        hotkey_text(Key::Exclamationmark, Some(Key::Num1), all, false).as_deref(),
        Some("Ctrl+Alt+Shift+1")
    );
}

#[test]
fn positions_are_put_in_words() {
    let area = |x| WindowRect {
        x,
        y: 0,
        width: 1920,
        height: 1040,
    };
    let monitors = [area(0), area(1920)];
    let rect = |x, y, width, height| WindowRect {
        x,
        y,
        width,
        height,
    };
    assert_eq!(place_words(rect(0, 0, 960, 520), &monitors), "1, top left");
    assert_eq!(
        place_words(rect(2880, 520, 960, 520), &monitors),
        "2, bottom right"
    );
    assert_eq!(place_words(area(1920), &monitors), "2, full");
}

mod groups;
mod lag;
