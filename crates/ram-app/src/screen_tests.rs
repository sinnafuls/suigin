//! The Running and Groups pages, on fake clients.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use eframe::egui::{self, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ram_core::account::JoinTarget;
use ram_core::groups::GroupConfig;
use ram_core::instance::{ProcessKey, RelaunchPolicy, WindowRect};
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockProcesses};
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
use crate::dialog::Dialog;
use crate::theme;
use crate::view::{GroupDialog, Layout, hotkey_text, place_words};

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
            pick_script_file: Arc::new(|| None),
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

    fn data(&self) -> VaultData {
        self.vault.open(&VaultKey::WindowsUser).unwrap()
    }

    fn saved_group(&self, group: &str) -> GroupConfig {
        self.data().grouping.config_or_default(group)
    }

    /// The accounts saved as members of a group.
    fn saved_members(&self, group: &str) -> Vec<AccountId> {
        let data = self.data();
        let members = data.accounts.iter().filter(|r| r.account.is_in(group));
        members.map(|r| r.account.id).collect()
    }

    /// A group of these accounts, each with a game of its own.
    fn save_group(&mut self, name: &str, accounts: &[usize], hotkey: Option<&str>) {
        let ids: Vec<AccountId> = accounts.iter().map(|&at| self.id(at)).collect();
        let target = JoinTarget::Place {
            place: PlaceId(1234),
        };
        let config = GroupConfig {
            group: name.to_owned(),
            places: ids.iter().map(|&id| (id, target.clone())).collect(),
            hotkey: hotkey.map(str::to_owned),
            ..GroupConfig::default()
        };
        self.runtime.block_on(async {
            self.engine.create_group(name).await.unwrap();
            self.engine.set_members(name, &ids, true).await.unwrap();
            self.engine.save_group_config(config).await.unwrap();
        });
        self.wait(|app| {
            let saved = app.groups.data.config(name);
            saved.is_some_and(|c| c.places.len() == ids.len())
                && app.members_of(name).len() == ids.len()
        });
    }

    /// The page of a group, in a window tall enough to reach all of it.
    fn open_group(&mut self, group: &str) {
        self.harness.set_size(egui::vec2(1180.0, 2000.0));
        self.app().open_page(Page::Groups);
        self.app().select_group(group.to_owned());
        self.turn();
        self.turn();
    }

    /// The last control of that name, such as the one in a dialog.
    fn click_last(&mut self, label: &str) {
        self.harness
            .query_all_by_label(label)
            .last()
            .unwrap()
            .click();
        self.harness.step();
        self.harness.step();
    }

    /// Types into the dialog that names a group, and saves it.
    fn name_dialog(&mut self, text: &str) {
        let Some(Dialog::Groups(GroupDialog::Name { name, .. })) = &mut self.app().dialog else {
            panic!("no dialog");
        };
        text.clone_into(name);
        self.turn();
        self.click("Save");
        self.settle();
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
fn a_group_is_made_named_given_accounts_and_deleted_after_asking() {
    let mut rig = Rig::new(true);
    rig.open_group("Default");
    rig.click("New group");
    rig.name_dialog("Group 1");
    assert!(rig.data().grouping.config("Group 1").is_some());

    rig.click("Rename");
    rig.name_dialog("  Evening  ");
    assert!(rig.data().grouping.config("Evening").is_some());
    assert!(rig.data().grouping.config("Group 1").is_none());
    assert_eq!(rig.app().groups.group.as_deref(), Some("Evening"));
    // An empty name cannot be saved.
    rig.click("Rename");
    rig.name_dialog("");
    rig.press(Modifiers::NONE, Key::Escape);
    rig.settle();
    assert!(rig.data().grouping.config("Evening").is_some());

    rig.click("Add accounts");
    rig.click("zz_two");
    rig.click("Add 1 selected");
    rig.settle();
    assert_eq!(rig.saved_members("Evening"), [rig.id(1)]);

    rig.click("Delete");
    assert!(rig.shows("Delete Evening?"));
    assert!(rig.shows("The accounts are kept."));
    rig.press(Modifiers::NONE, Key::Escape);
    rig.settle();
    assert!(rig.data().grouping.config("Evening").is_some());
    rig.click("Delete");
    rig.click_last("Delete");
    rig.settle();
    assert!(rig.data().grouping.config("Evening").is_none());
    assert_eq!(rig.data().accounts.len(), 3);
    assert!(rig.app().dialog.is_none());
    assert!(!rig.shows("Evening"));
}

#[test]
fn the_hotkey_field_records_keys_and_refuses_a_duplicate() {
    let mut rig = Rig::new(true);
    rig.save_group("First", &[0], Some("Ctrl+Alt+1"));
    rig.save_group("Second", &[1], None);
    rig.open_group("Second");
    let field = "Hotkey: None. Press to record a new one";
    let held = Modifiers::CTRL | Modifiers::COMMAND | Modifiers::ALT;

    rig.click(field);
    assert!(rig.app().groups.recording);
    rig.press(held, Key::Num1);
    rig.settle();
    assert!(rig.shows("Ctrl+Alt+1 already launches First."));
    assert_eq!(rig.saved_group("Second").hotkey, None);

    rig.click(field);
    // Ctrl+2 would otherwise switch pages.
    rig.press(Modifiers::CTRL | Modifiers::COMMAND, Key::Num2);
    rig.settle();
    assert_eq!(rig.app().page, Page::Groups);
    assert_eq!(rig.saved_group("Second").hotkey.as_deref(), Some("Ctrl+2"));

    rig.click("Hotkey: Ctrl 2. Press to record a new one");
    rig.press(Modifiers::NONE, Key::Delete);
    rig.settle();
    assert_eq!(rig.saved_group("Second").hotkey, None);
}

#[test]
fn launching_a_group_shows_each_account_and_what_failed() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0, 1], None);
    rig.launcher
        .failures
        .lock()
        .unwrap()
        .push_back(LaunchError::ClientNotFound);
    rig.open_group("Farm");
    rig.click("Launch Farm");
    rig.settle();
    rig.scan(|app| app.running.len() == 1);
    assert!(rig.shows("Started 1 of 2, 1 failed"));
    assert!(rig.shows("Launch: zz_one"));
    assert!(rig.shows("Launch: zz_two"));
    assert!(rig.shows("Retry all failed"));
}

#[test]
fn launching_without_multi_instance_points_to_the_setting() {
    let mut rig = Rig::new(false);
    rig.save_group("Both", &[0, 1], None);
    rig.open_group("Both");
    rig.click("Launch group");
    rig.settle();
    assert!(rig.shows("Only one client can run at a time"));
    assert!(rig.shows("Open settings"));
    assert_eq!(*rig.launcher.started.lock().unwrap(), 0);
}

#[test]
fn saved_and_grid_positions_appear_in_the_preview() {
    let mut rig = Rig::new(true);
    rig.save_group("Tiles", &[0, 1], None);
    rig.open_group("Tiles");
    rig.wait(|app| !app.monitors.is_empty());
    assert!(rig.shows("2 without a saved position"));
    rig.app().groups.layout = Layout::Grid;
    rig.turn();
    assert!(rig.shows("Window of zz_one"));
    assert!(rig.shows("only the windows of clients launched from this group"));
    rig.click("Save to this group");
    rig.settle();
    let windows = rig.saved_group("Tiles").windows;
    assert_eq!(windows[&rig.id(0)].x, 0);
    assert_eq!(windows[&rig.id(1)].x, 960);
}

#[test]
fn notices_stack_and_open_under_the_pointer() {
    let mut rig = Rig::new(true);
    rig.app().warn("First thing", "Do this.");
    rig.app().warn("Second thing", "");
    rig.app().warn("Third thing", "");
    rig.turn();
    rig.turn();
    assert!(rig.shows("Third thing") && rig.shows("2 more"));
    assert!(!rig.shows("First thing"));
    let at = rig.harness.get_by_label("Third thing").rect().center();
    rig.harness.hover_at(at);
    rig.turn();
    rig.turn();
    assert!(rig.shows("First thing") && rig.shows("Second thing"));
    let screen = rig.harness.ctx.content_rect();
    let first = rig.harness.get_by_label("First thing").rect();
    assert!(first.left() > screen.center().x && first.bottom() < at.y);
    // The oldest is at the top.
    let close = rig.harness.get_all_by_label("Dismiss").next().unwrap();
    close.click();
    rig.turn();
    rig.turn();
    let left: Vec<_> = rig
        .app()
        .notices
        .iter()
        .map(|n| n.text.message.clone())
        .collect();
    assert_eq!(left, ["Second thing", "Third thing"]);
}

#[test]
fn fit_to_screen_is_saved_with_the_group_and_replaces_the_presets() {
    let mut rig = Rig::new(true);
    rig.save_group("Tiles", &[0, 1], None);
    rig.open_group("Tiles");
    rig.wait(|app| !app.monitors.is_empty());
    assert!(rig.shows("Saved positions") && !rig.shows("Windows per row"));
    // The row's text has the same name.
    let switch = egui::accesskit::Role::CheckBox;
    let harness = &mut rig.harness;
    harness
        .get_by_role_and_label(switch, "Fit to screen")
        .click();
    harness.step();
    rig.settle();
    assert_eq!(rig.saved_group("Tiles").fit, Some(Default::default()));
    rig.turn();
    assert!(rig.shows("Windows per row") && rig.shows("Window of zz_one"));
    assert!(!rig.shows("Saved positions"));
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

mod batch;
mod client_menu;
mod config;
mod double_click;
mod groups;
mod lag;
mod members;
mod protected;
