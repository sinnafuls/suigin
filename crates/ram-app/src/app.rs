//! Application state and the actions on it. Drawing is in `view`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;
use ram_core::account::JoinTarget;
use ram_core::instance::{InstanceSnapshot, WindowRect};
use ram_core::roblox::Presence;
use ram_core::scripts::RemoteLoader;
use ram_core::settings::{ApiScope, FavouriteGame, RecentGame, RemoteScope, Settings, Theme};
use ram_core::traits::{Backup, VaultKey};
use ram_core::{
    Account, AccountId, Event, Explain, Explanation, LaunchError, LaunchStage, PlaceId,
    SecretString, SessionHealth, Severity, UserId, VaultError,
};
use ram_engine::{Engine, EngineError};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

use crate::account_list::{
    DropTarget, Selection, ViewSort, alphabetical, drop_accounts, shown_name,
};
use crate::background::{Background, update};
use crate::browser::Access;
use crate::clipboard::{self, ClearSecret, CopySecret, SecretKind};
use crate::dialog::{CookieEntry, Dialog, Gate, Import, ImportStep, Restore, Risk, SecretInput};
use crate::draft::Draft;
use crate::launch::{LaunchForm, Mode, fields_of, game_target, user_target};
use crate::protect::Held;
use crate::services::Services;
pub(crate) use crate::view::Page;
use crate::view::settings::scripts::ScriptsPage;
use crate::view::settings::search::SearchState;
use crate::view::{
    ConfigPage, GameTab, Games, GroupDialog, GroupTab, GroupsPage, HistoryView, Running,
    ScheduleDialog, SchedulePage, ServerForm, Tools,
};
use crate::widgets::Face;
use crate::{FrameReport, Probe, Scene, theme, win};
use ram_browser::BrowserHost;

const MIN_PRESENCE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_NOTICES: usize = 8;

/// What the app needs from the desktop, replaced in tests.
pub(crate) struct Platform {
    pub clipboard: Box<dyn FnMut() -> Option<SecretString>>,
    /// Blocks until the user chose a script file or gave up. It is only read.
    pub pick_script_file: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    /// Blocks until the user chose a file or gave up.
    pub pick_file: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    /// The same for a text file of cookies. It is only read.
    pub pick_cookie_file: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    /// `None` when browser windows are not available.
    pub browser: Option<BrowserHost>,
    pub copy_secret: CopySecret,
    pub clear_secret: ClearSecret,
    /// Opens the folder of the account file.
    pub show_folder: Arc<dyn Fn() + Send + Sync>,
}

/// `%LOCALAPPDATA%\suigin`, where the account file is.
fn data_folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join("suigin"))
}

impl Platform {
    pub fn system() -> Self {
        Self {
            clipboard: Box::new(|| {
                let text = arboard::Clipboard::new().ok()?.get_text().ok()?;
                Some(text.into())
            }),
            pick_file: Arc::new(|| {
                rfd::FileDialog::new()
                    .set_title("Choose AccountData.json of the original app")
                    .add_filter("Account file or backup", &["json", "backup", "bak"])
                    .add_filter("All files", &["*"])
                    .pick_file()
            }),
            pick_script_file: Arc::new(|| {
                rfd::FileDialog::new()
                    .set_title("Choose a script")
                    .add_filter("Luau scripts", &["lua", "luau"])
                    .add_filter("Text files", &["txt"])
                    .add_filter("All files", &["*"])
                    .pick_file()
            }),
            pick_cookie_file: Arc::new(|| {
                rfd::FileDialog::new()
                    .set_title("Choose a cookie file")
                    .add_filter("Text files", &["txt"])
                    .add_filter("All files", &["*"])
                    .pick_file()
            }),
            browser: data_folder().map(|data| BrowserHost::new(data.join("browser"), None)),
            copy_secret: Arc::new(clipboard::system_copy),
            clear_secret: Arc::new(clipboard::system_clear),
            show_folder: Arc::new(|| {
                if let Some(folder) = data_folder() {
                    // The user sees whether a window appeared.
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(folder)
                        .spawn();
                }
            }),
        }
    }
}

pub(crate) enum Phase {
    Checking,
    CheckFailed {
        why: Explanation,
        /// The file cannot be read, so a saved copy may be the way out.
        unreadable: bool,
    },
    Create(Gate),
    Unlock(Gate),
    /// The account file cannot be read.
    Damaged(Damaged),
    Open,
}

/// The screen that gets out of an unreadable account file.
pub(crate) struct Damaged {
    pub why: Explanation,
    /// Opened from Unlock by choice: the file may be fine.
    pub asked: bool,
    /// Why the saved copies could not be listed. There may be some.
    pub unlisted: Option<Explanation>,
    /// For a backup that has one.
    pub password: SecretInput,
    pub busy: bool,
    pub error: Option<Explanation>,
    /// Starting over was asked for and waits for the second press.
    pub confirm_fresh: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    General,
    Launching,
    MultiInstance,
    Watcher,
    Windows,
    Notifications,
    Captcha,
    Proxies,
    Privacy,
    Scripts,
    LocalApi,
    Remote,
    Themes,
    Config,
    Backups,
    Password,
    About,
}

impl Tab {
    pub const ALL: [(Self, &'static str); 17] = [
        (Self::General, "General"),
        (Self::Launching, "Launching"),
        (Self::MultiInstance, "Multi-instance"),
        (Self::Watcher, "Watcher"),
        (Self::Windows, "Windows"),
        (Self::Notifications, "Notifications"),
        (Self::Captcha, "Captcha"),
        (Self::Proxies, "Proxies"),
        (Self::Privacy, "Privacy"),
        (Self::Scripts, "Scripts"),
        (Self::LocalApi, "Local API"),
        (Self::Remote, "Remote"),
        (Self::Themes, "Themes"),
        (Self::Config, "Config"),
        (Self::Backups, "Backups"),
        (Self::Password, "Password"),
        (Self::About, "About"),
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PanelTab {
    #[default]
    Details,
    Rules,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeAction {
    /// Opens the multi-instance settings.
    MultiInstance,
    SignIn(AccountId),
    /// Opens the account's browser, to answer a security check.
    OpenBrowser(AccountId),
    /// Opens About, where an update is offered.
    Update,
    /// Stops a restart or shutdown a remote command asked for.
    CancelPower,
}

pub(crate) struct Notice {
    pub severity: Severity,
    pub text: Explanation,
    pub action: Option<NoticeAction>,
    /// How long it has been on screen, not counting while it is being read.
    pub age: std::time::Duration,
}

/// The parts of the accounts page that F6 moves between.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Zone {
    #[default]
    List,
    LaunchBar,
    Panel,
}

pub(crate) struct App {
    pub engine: Arc<Engine>,
    pub background: Background,
    pub platform: Platform,
    pub probe: Option<Box<dyn Probe>>,
    pub services: Services,

    pub phase: Phase,
    pub page: Page,
    pub settings_tab: Tab,
    pub settings_search: SearchState,
    /// The hooked window. `None` in tests.
    pub frame: Option<win::Frame>,
    /// Windows animations are on.
    pub animate: bool,
    pub narrow: bool,
    /// The keyboard's menu key was pressed in this frame.
    pub menu_key: bool,
    /// Open the import as soon as the new account file is ready.
    pub import_next: bool,
    pub dialog: Option<Dialog>,
    serial: u64,

    pub accounts: Vec<Account>,
    /// As saved, or about to be.
    pub settings: Settings,
    /// As shown on the settings pages.
    pub editing: Settings,
    /// Unsaved theme, shown as a preview.
    pub theme_draft: Option<Theme>,
    pub applied_theme: Option<Theme>,
    pub health: HashMap<AccountId, SessionHealth>,
    pub presence: HashMap<UserId, Presence>,
    /// Pictures, once something loads them.
    pub faces: HashMap<UserId, Face>,
    pub access: Access,
    pub stages: HashMap<AccountId, LaunchStage>,
    pub instances: HashMap<AccountId, InstanceSnapshot>,
    pub favourites: Vec<FavouriteGame>,
    pub recent: Vec<RecentGame>,
    /// Work areas, for saved window places.
    pub monitors: Vec<WindowRect>,
    pub launch: LaunchForm,
    pub running: Running,
    pub history: HistoryView,

    pub search: String,
    pub collapsed: HashSet<String>,
    pub sort: ViewSort,
    pub selection: Selection,
    pub draft: Option<Draft>,
    pub focus_search: bool,
    pub focus_alias: bool,
    pub scroll_to_cursor: bool,
    pub scroll_to: Option<f32>,
    pub rows_shown: usize,
    /// The menu of the cursor row is open, inside the app.
    pub row_menu: bool,
    /// The account menu in its own window.
    pub native_menu: crate::view::native_menu::State,
    /// Its first item still has to take the keyboard.
    pub menu_focus: bool,
    pub grid: bool,
    /// The side panel of a narrow window.
    pub panel_open: bool,
    pub panel_tab: PanelTab,
    /// The group is being typed rather than chosen.
    pub new_group: bool,
    pub zone: Zone,
    pub focus_zone: bool,
    /// A list row had the keyboard in the last frame.
    pub row_focused: bool,

    pub games: Games,
    pub schedule: SchedulePage,
    pub config: ConfigPage,
    pub groups: GroupsPage,
    pub scripts: ScriptsPage,
    pub script_view: crate::view::ScriptsView,
    /// The account tools, while that subpage is open.
    pub tools: Option<Tools>,

    pub backups: Option<Vec<Backup>>,
    pub new_key: Gate,

    pub notices: Vec<Notice>,
    pub toasts: crate::view::toasts::Toasts,
    /// Set while changes are in memory only.
    pub unsaved: Option<Explanation>,
    /// Accounts checked so far and in all, while several are being checked.
    pub checking: Option<(usize, usize)>,
    pub exiting: bool,
    pub may_close: bool,

    events: JoinHandle<()>,
    presence_timer: Option<(Duration, JoinHandle<()>)>,
}

impl Drop for App {
    fn drop(&mut self) {
        self.events.abort();
        if let Some((_, timer)) = &self.presence_timer {
            timer.abort();
        }
    }
}

impl App {
    pub fn new(engine: Arc<Engine>, runtime: Handle, platform: Platform) -> Self {
        let background = Background::new(runtime);
        let mut events = engine.events();
        let poster = background.poster.clone();
        let events = background.runtime.spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => poster.post(update(move |app| app.on_event(event))),
                    // Something was missed, so read everything again.
                    Err(RecvError::Lagged(_)) => poster.post(update(App::refetch)),
                    Err(RecvError::Closed) => return,
                }
            }
        });
        let mut app = Self {
            engine,
            background,
            platform,
            probe: None,
            services: Services::default(),
            phase: Phase::Checking,
            page: Page::Accounts,
            settings_tab: Tab::General,
            settings_search: SearchState::default(),
            frame: None,
            animate: true,
            narrow: false,
            menu_key: false,
            import_next: false,
            dialog: None,
            serial: 0,
            accounts: Vec::new(),
            settings: Settings::default(),
            editing: Settings::default(),
            theme_draft: None,
            applied_theme: None,
            health: HashMap::new(),
            presence: HashMap::new(),
            faces: HashMap::new(),
            access: Access::default(),
            stages: HashMap::new(),
            instances: HashMap::new(),
            games: Games::default(),
            schedule: SchedulePage::default(),
            config: ConfigPage::default(),
            groups: GroupsPage::default(),
            scripts: ScriptsPage::default(),
            script_view: crate::view::ScriptsView::default(),
            tools: None,
            favourites: Vec::new(),
            recent: Vec::new(),
            monitors: Vec::new(),
            launch: LaunchForm::default(),
            running: Running::default(),
            history: HistoryView::default(),
            search: String::new(),
            collapsed: HashSet::new(),
            sort: ViewSort::Manual,
            selection: Selection::default(),
            draft: None,
            focus_search: false,
            focus_alias: false,
            scroll_to_cursor: false,
            scroll_to: None,
            rows_shown: 0,
            row_menu: false,
            native_menu: Default::default(),
            menu_focus: false,
            grid: false,
            panel_open: false,
            panel_tab: PanelTab::Details,
            new_group: false,
            zone: Zone::List,
            focus_zone: false,
            row_focused: false,
            backups: None,
            new_key: Gate::default(),
            notices: Vec::new(),
            toasts: Default::default(),
            unsaved: None,
            checking: None,
            exiting: false,
            may_close: false,
            events,
            presence_timer: None,
        };
        app.check_vault();
        app
    }

    pub fn attach(&mut self, window: &egui::Context) {
        self.background.attach(window);
    }

    /// Applies what the background finished.
    pub fn drain(&mut self) {
        while let Some(change) = self.background.next() {
            change(self);
        }
    }

    pub fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    // ------------------------------------------------------------- messages

    fn notice(&mut self, severity: Severity, text: Explanation) {
        self.act_notice(severity, text, None);
    }

    pub(crate) fn act_notice(
        &mut self,
        severity: Severity,
        text: Explanation,
        action: Option<NoticeAction>,
    ) {
        self.notices.retain(|n| n.text != text);
        self.notices.push(Notice {
            severity,
            text,
            action,
            age: std::time::Duration::ZERO,
        });
        if self.notices.len() > MAX_NOTICES {
            self.notices.remove(0);
        }
    }

    pub fn info(&mut self, message: impl Into<String>) {
        let text = Explanation {
            message: message.into(),
            next_step: String::new(),
        };
        self.notice(Severity::Info, text);
    }

    pub fn warn(&mut self, message: impl Into<String>, next_step: impl Into<String>) {
        let text = Explanation {
            message: message.into(),
            next_step: next_step.into(),
        };
        self.notice(Severity::Warning, text);
    }

    pub fn report(&mut self, error: &EngineError) {
        self.notice(Severity::Error, error.explain());
    }

    /// The outcome of a call that saves. A save failure stays on screen until a
    /// later save works.
    pub fn saved<T>(&mut self, result: Result<T, EngineError>) -> Option<T> {
        match result {
            Ok(value) => {
                self.unsaved = None;
                Some(value)
            }
            Err(error @ EngineError::Vault(_)) => {
                self.unsaved = Some(error.explain());
                None
            }
            Err(error) => {
                self.report(&error);
                None
            }
        }
    }

    /// Runs an engine call that changes saved data, after those before it.
    pub fn change<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, EngineError>> + Send + 'static,
    ) {
        self.background.write(async move {
            let result = work.await;
            update(move |app| {
                app.saved(result);
                app.refetch();
            })
        });
    }

    pub fn save_again(&self) {
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.flush().await });
    }

    fn on_event(&mut self, event: Event) {
        self.running.on_event(&event);
        match event {
            Event::DataChanged => {
                let removed = self.engine.take_removed_finished();
                if !removed.is_empty() {
                    self.discard_browsers(&removed);
                }
                self.refetch();
            }
            Event::Health { account, health } => {
                self.health.insert(account, health);
            }
            Event::AccountState { account, state } => self.on_account_state(account, state),
            Event::CheckProgress { done, total } => {
                if self.checking.is_some() {
                    self.checking = Some((done, total));
                }
            }
            Event::Presence { presences } => {
                self.presence
                    .extend(presences.into_iter().map(|p| (p.user, p)));
            }
            Event::Notice {
                severity,
                message,
                next_step,
            } => {
                let next_step = next_step.unwrap_or_default();
                self.notice(severity, Explanation { message, next_step });
                // The engine reports failed saves this way, so see whether
                // anything is still unsaved.
                if severity == Severity::Error {
                    self.save_again();
                }
            }
            Event::Launch { account, stage } => self.on_launch(account, stage),
            Event::Instance { instance } => {
                if let Some(account) = instance.account {
                    self.instances.insert(account, instance);
                }
            }
            Event::InstanceGone { process, account } => {
                if let Some(account) = account
                    && self
                        .instances
                        .get(&account)
                        .is_some_and(|i| i.process == process)
                {
                    self.instances.remove(&account);
                }
            }
            Event::ScriptsChanged => self.load_scripts(),
            // Only the Running page shows these. A marker comes with a notice.
            Event::QueuePaused { .. } | Event::Relaunch { .. } | Event::MemoryMarker { .. } => {}
        }
    }

    pub fn refetch(&mut self) {
        let (Ok(accounts), Ok(settings)) = (self.engine.accounts(), self.engine.settings()) else {
            return;
        };
        self.accounts = accounts;
        // A change still on its way to the engine must not be undone here.
        if self.background.writing.load(Ordering::SeqCst) == 0 {
            if self.editing == self.settings {
                self.editing = settings.clone();
            }
            self.settings = settings;
        }
        // The last approved script host went: Scripts is no longer offered.
        if !self.page.offered(self) {
            self.open_page(Page::Accounts);
        }
        self.selection.retain(&self.accounts);
        self.favourites = self.engine.favourites().unwrap_or_default();
        self.recent = self.engine.recent().unwrap_or_default();
        if let Some(draft) = &self.draft {
            match self.accounts.iter().find(|a| a.id == draft.id) {
                Some(account) if !draft.is_changed() => self.draft = Some(Draft::new(account)),
                Some(_) => {}
                None => self.draft = None,
            }
        }
        self.load_running();
        self.load_schedules();
        self.load_groups();
        self.load_scripts();
        self.script_view
            .follow(self.engine.script_library().unwrap_or_default());
        self.time_presence();
        self.sync_services();
    }

    fn time_presence(&mut self) {
        let general = &self.settings.general;
        let wanted = general
            .show_presence
            .then(|| general.presence_interval.max(MIN_PRESENCE_INTERVAL));
        if wanted == self.presence_timer.as_ref().map(|(every, _)| *every) {
            return;
        }
        if let Some((_, timer)) = self.presence_timer.take() {
            timer.abort();
        }
        let Some(every) = wanted else {
            self.presence.clear();
            return;
        };
        let (engine, poster) = (Arc::clone(&self.engine), self.background.poster.clone());
        let timer = self.background.runtime.spawn(async move {
            loop {
                if let Err(error) = engine.refresh_presence().await {
                    poster.post(update(move |app| app.report(&error)));
                }
                tokio::time::sleep(every).await;
            }
        });
        self.presence_timer = Some((every, timer));
    }

    // ---------------------------------------------------------------- vault

    pub fn check_vault(&mut self) {
        self.phase = Phase::Checking;
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.vault_needs_password().await;
            update(move |app| match found {
                Ok(None) => app.phase = Phase::Create(Gate::default()),
                Ok(Some(true)) => app.phase = Phase::Unlock(Gate::default()),
                Ok(Some(false)) => {
                    app.phase = Phase::Unlock(Gate::default());
                    app.open_vault(VaultKey::WindowsUser);
                }
                Err(error @ EngineError::Vault(VaultError::Corrupt(_))) => {
                    app.damaged(error.explain());
                }
                Err(error) => {
                    app.phase = Phase::CheckFailed {
                        why: error.explain(),
                        unreadable: matches!(error, EngineError::Vault(VaultError::Io(_))),
                    };
                }
            })
        });
    }

    fn open_vault(&mut self, key: VaultKey) {
        let (Phase::Create(gate) | Phase::Unlock(gate)) = &mut self.phase else {
            return;
        };
        if gate.busy {
            return;
        }
        gate.busy = true;
        gate.error = None;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let opened = engine.unlock(key).await;
            update(move |app| match opened {
                Ok(()) => app.opened(),
                Err(error @ EngineError::Vault(VaultError::Corrupt(_))) => {
                    app.damaged(error.explain());
                }
                Err(error) => {
                    if let Phase::Create(gate) | Phase::Unlock(gate) = &mut app.phase {
                        gate.busy = false;
                        gate.wrong_password =
                            matches!(error, EngineError::Vault(VaultError::Decrypt));
                        gate.error = Some(error.explain());
                    }
                }
            })
        });
    }

    fn opened(&mut self) {
        self.phase = Phase::Open;
        self.refetch();
        self.load_monitors();
        if std::mem::take(&mut self.import_next) {
            self.open_import();
        }
    }

    pub fn damaged(&mut self, why: Explanation) {
        self.phase = Phase::Damaged(Damaged {
            why,
            asked: false,
            unlisted: None,
            password: SecretInput::default(),
            busy: false,
            error: None,
            confirm_fresh: false,
        });
        self.backups = None;
        self.load_backups();
    }

    /// Replaces the unreadable file with a backup and opens it.
    pub fn recover(&mut self, name: String) {
        let Phase::Damaged(screen) = &mut self.phase else {
            return;
        };
        if std::mem::replace(&mut screen.busy, true) {
            return;
        }
        screen.error = None;
        let key = if screen.password.0.is_empty() {
            VaultKey::WindowsUser
        } else {
            VaultKey::Password(screen.password.take())
        };
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let recovered = engine.recover(name, key).await;
            update(move |app| match recovered {
                Ok(()) => app.opened(),
                Err(error) => app.recovery_failed(&error),
            })
        });
    }

    /// Puts the file and its backups aside and goes to the first run.
    pub fn start_fresh(&mut self) {
        let Phase::Damaged(screen) = &mut self.phase else {
            return;
        };
        if std::mem::replace(&mut screen.busy, true) {
            return;
        }
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.set_aside().await;
            update(move |app| match done {
                Ok(()) => app.check_vault(),
                Err(error) => app.recovery_failed(&error),
            })
        });
    }

    fn recovery_failed(&mut self, error: &EngineError) {
        if let Phase::Damaged(screen) = &mut self.phase {
            screen.busy = false;
            screen.error = Some(error.explain());
        }
    }

    /// The Unlock or Create button.
    pub fn submit_gate(&mut self) {
        let creating = matches!(self.phase, Phase::Create(_));
        let (Phase::Create(gate) | Phase::Unlock(gate)) = &mut self.phase else {
            return;
        };
        if gate.busy {
            return;
        }
        match new_key(gate, creating) {
            Ok(key) => self.open_vault(key),
            Err(why) => gate.error = Some(why),
        }
    }

    pub fn change_password(&mut self) {
        if self.new_key.busy {
            return;
        }
        let key = match new_key(&mut self.new_key, true) {
            Ok(key) => key,
            Err(why) => {
                self.new_key.error = Some(why);
                return;
            }
        };
        self.new_key.busy = true;
        self.new_key.error = None;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let changed = engine.change_key(key).await;
            update(move |app| {
                app.new_key.busy = false;
                match changed {
                    Ok(()) => {
                        app.unsaved = None;
                        app.new_key = Gate::default();
                        app.info("The account file is now protected the new way.");
                    }
                    Err(error) => {
                        app.new_key.error = Some(error.explain());
                        app.saved::<()>(Err(error));
                    }
                }
            })
        });
    }

    pub fn load_backups(&mut self) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.backups().await;
            update(move |app| match found {
                Ok(backups) => app.backups = Some(backups),
                Err(error) => {
                    app.backups = Some(Vec::new());
                    // Notices are not drawn on that screen.
                    if let Phase::Damaged(screen) = &mut app.phase {
                        screen.unlisted = Some(error.explain());
                    } else {
                        app.report(&error);
                    }
                }
            })
        });
    }

    pub fn ask_restore(&mut self, backup: Backup) {
        let serial = self.next_serial();
        self.dialog = Some(Dialog::Restore(Restore {
            serial,
            backup,
            password: Default::default(),
            busy: false,
            error: None,
        }));
    }

    pub fn restore(&mut self) {
        let Some(Dialog::Restore(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.busy {
            return;
        }
        dialog.busy = true;
        dialog.error = None;
        let key = if dialog.password.0.is_empty() {
            VaultKey::WindowsUser
        } else {
            VaultKey::Password(dialog.password.take())
        };
        let (serial, name) = (dialog.serial, dialog.backup.name.clone());
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let mut events = engine.events();
            let restored = engine.restore_backup(name, key).await;
            // A save failure comes after the data was replaced, which the event
            // shows. The other errors mean the backup could not be opened.
            let replaced = matches!(events.try_recv(), Ok(Event::DataChanged));
            update(move |app| {
                let unreadable = matches!(
                    restored,
                    Err(EngineError::Vault(
                        VaultError::Decrypt
                            | VaultError::PasswordRequired
                            | VaultError::WrongUserOrPc
                            | VaultError::TooNew { .. }
                            | VaultError::Corrupt(_)
                    ))
                );
                let loaded = restored.is_ok() || (replaced && !unreadable);
                if loaded {
                    if app.saved(restored).is_some() {
                        app.info("The backup was restored.");
                    }
                    app.draft = None;
                    app.dialog = None;
                    app.refetch();
                    app.load_backups();
                } else if let Err(error) = restored
                    && let Some(Dialog::Restore(dialog)) = &mut app.dialog
                    && dialog.serial == serial
                {
                    dialog.busy = false;
                    dialog.error = Some(error.explain());
                }
            })
        });
    }

    // ------------------------------------------------------------- accounts

    pub fn account(&self, id: AccountId) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    /// The name to show for an account, honouring hide-usernames.
    pub fn name_of(&self, id: AccountId) -> String {
        match self.accounts.iter().position(|a| a.id == id) {
            Some(at) => shown_name(
                &self.accounts[at],
                self.settings.general.hide_usernames,
                at + 1,
            ),
            None => "a removed account".to_owned(),
        }
    }

    pub fn selected(&self) -> Vec<AccountId> {
        self.selection.in_order(&self.accounts)
    }

    /// The account the side panel shows.
    pub fn shown_in_panel(&self) -> Option<AccountId> {
        self.selected().first().copied()
    }

    /// Keeps the side panel on the single selected account. Changes to the one
    /// left behind are saved, not dropped.
    pub fn follow_selection(&mut self) {
        let wanted = self.shown_in_panel();
        if wanted == self.draft.as_ref().map(|d| d.id) {
            return;
        }
        // What cannot be saved stays open rather than being thrown away.
        if let Some(id) = self.unsavable_draft() {
            self.selection.set(id);
            self.save_draft();
            return;
        }
        self.save_draft();
        self.new_group = false;
        self.draft = wanted.and_then(|id| self.account(id)).map(Draft::new);
    }

    fn unsavable_draft(&self) -> Option<AccountId> {
        let draft = self.draft.as_ref()?;
        (draft.is_changed() && draft.edit().is_err()).then_some(draft.id)
    }

    pub fn save_draft(&mut self) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        if !draft.is_changed() {
            return;
        }
        let id = draft.id;
        match draft.edit() {
            Ok(edit) => {
                // What was just sent is now the starting point.
                draft.original = draft.now.clone();
                let engine = Arc::clone(&self.engine);
                self.change(
                    async move { engine.edit_account(id, |account| edit.apply(account)).await },
                );
            }
            Err(why) => {
                let name = self.name_of(id);
                self.warn(format!("Changes to {name} were not saved."), why);
            }
        }
    }

    pub fn move_to_group(&mut self, ids: Vec<AccountId>, group: String) {
        let engine = Arc::clone(&self.engine);
        self.change(async move {
            engine
                .edit_accounts(&ids, |a| a.list_under(group.clone()))
                .await
        });
    }

    pub fn drop_on(&mut self, moving: &[AccountId], target: &DropTarget) {
        let grouped = self.settings.general.show_groups;
        let Some(change) = drop_accounts(&self.accounts, moving, target, grouped) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.arrange_accounts(&change.order, change.regroup).await });
    }

    pub fn sort_by_name(&mut self) {
        let order = alphabetical(&self.accounts);
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.reorder_accounts(&order).await });
    }

    pub fn clear_history(&mut self) {
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.clear_history().await });
    }

    pub fn ask_remove(&mut self) {
        let ids = self.selected();
        if !ids.is_empty() {
            self.dialog = Some(Dialog::Remove(ids));
        }
    }

    pub fn remove(&mut self, ids: Vec<AccountId>) {
        self.draft = None;
        self.discard_browsers(&ids);
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.remove_accounts(&ids).await });
    }

    // ------------------------------------------------------------ launching

    pub fn load_monitors(&mut self) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.monitors().await;
            // Without them a window place can only be kept or cleared.
            update(move |app| app.monitors = found.unwrap_or_default())
        });
    }

    /// The name of a game the app has seen.
    pub fn game_name(&self, place: PlaceId) -> Option<&str> {
        self.recent
            .iter()
            .find(|g| g.place == place && !g.name.is_empty())
            .map(|g| g.name.as_str())
    }

    /// Fills the launch bar from a favourite or a recent game.
    pub fn pick_game(&mut self, target: &JoinTarget) {
        match target {
            JoinTarget::FollowUser { user } => {
                self.launch.mode = Mode::Follow;
                self.launch.user = user.to_string();
            }
            target => {
                self.launch.mode = Mode::Game;
                (self.launch.game, self.launch.server) = fields_of(target);
            }
        }
    }

    /// Where each selected account would go.
    fn launch_jobs(&self) -> Result<Vec<(AccountId, JoinTarget)>, Explanation> {
        let ids = self.selected();
        let shared = match self.launch.mode {
            Mode::Follow => Some(user_target(&self.launch.user)),
            Mode::Game => game_target(&self.launch.game, &self.launch.server).transpose(),
        };
        if let Some(target) = shared {
            let target = target.map_err(|why| explanation("Nothing was launched.", why))?;
            return Ok(ids.into_iter().map(|id| (id, target.clone())).collect());
        }
        // Nothing typed: each account goes to its own saved game.
        ids.into_iter()
            .map(|id| {
                let target = self.account(id).and_then(|a| a.saved_target.clone());
                target.map(|t| (id, t)).ok_or_else(|| {
                    explanation(
                        &format!("{} has no saved game.", self.name_of(id)),
                        "Enter a game in the launch bar.",
                    )
                })
            })
            .collect()
    }

    pub fn launch_selected(&mut self) {
        if self.selection.len() == 0 {
            return;
        }
        // The saved game may have just been typed.
        self.save_draft();
        let jobs = match self.launch_jobs() {
            Ok(jobs) => jobs,
            Err(why) => return self.notice(Severity::Warning, why),
        };
        self.launch_jobs_now(jobs);
    }

    /// Starts these clients, after asking when one of them is protected.
    pub fn launch_jobs_now(&mut self, jobs: Vec<(AccountId, JoinTarget)>) {
        if jobs.iter().any(|job| self.is_protected(job.0)) {
            return self.ask_protected(Held::Launch(jobs));
        }
        self.start_jobs(jobs);
    }

    /// With the notice that leads to multi-instance.
    pub(crate) fn start_jobs(&mut self, jobs: Vec<(AccountId, JoinTarget)>) {
        let count = jobs.len();
        self.running.will_launch(&jobs);
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let queued = engine.launch(jobs);
            update(move |app| match queued {
                Ok(_) => {}
                Err(EngineError::Launch(LaunchError::NeedsMultiInstance)) => {
                    app.needs_multi_instance(count);
                }
                Err(error) => app.report(&error),
            })
        });
    }

    /// Several accounts were asked for while only one client can run.
    pub fn needs_multi_instance(&mut self, count: usize) {
        let text = explanation(
            "Only one client can run at a time",
            &format!(
                "You selected {count} accounts. Turn on multi-instance to launch them together."
            ),
        );
        self.act_notice(Severity::Warning, text, Some(NoticeAction::MultiInstance));
    }

    pub fn cancel_launch(&mut self, id: AccountId) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let done = engine.cancel_launch(id);
            update(move |app| {
                if let Err(error) = done {
                    app.report(&error);
                }
            })
        });
    }

    fn on_launch(&mut self, account: AccountId, stage: LaunchStage) {
        match stage {
            LaunchStage::Failed { message, next_step } => {
                self.stages.remove(&account);
                self.launch_failure(account, Explanation { message, next_step });
            }
            LaunchStage::Started { .. } | LaunchStage::Cancelled => {
                self.stages.remove(&account);
            }
            stage => {
                self.stages.insert(account, stage);
            }
        }
    }

    // ------------------------------------------------------- moving by keys

    /// Alt+Up and Alt+Down: past the neighbouring account.
    pub fn move_selected(&mut self, down: bool) {
        if self.sort != ViewSort::Manual {
            return;
        }
        let (visible, chosen) = (self.visible(), self.selected());
        let edge = if down {
            visible.iter().rposition(|id| chosen.contains(id))
        } else {
            visible.iter().position(|id| chosen.contains(id))
        };
        let next = edge.and_then(|at| {
            let at = if down {
                Some(at + 1)
            } else {
                at.checked_sub(1)
            };
            visible.get(at?).copied()
        });
        if let Some(id) = next {
            self.drop_on(&chosen, &DropTarget::Beside { id, after: down });
            self.scroll_to_cursor = true;
        }
    }

    pub fn sign_out_others(&mut self, id: AccountId) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let done = engine.sign_out_others(id).await;
            update(move |app| {
                if app.saved(done).is_some() {
                    app.info("All other sessions of that account were signed out.");
                }
            })
        });
    }

    pub fn open_cookie(&mut self, account: Option<AccountId>) {
        let serial = self.next_serial();
        self.dialog = Some(Dialog::Cookie(CookieEntry {
            account,
            serial,
            ..CookieEntry::default()
        }));
    }

    // --------------------------------------------------------------- import

    pub fn open_import(&mut self) {
        let serial = self.next_serial();
        self.dialog = Some(Dialog::Import(Import::new(serial)));
    }

    fn import(&mut self, serial: u64) -> Option<&mut Import> {
        match &mut self.dialog {
            Some(Dialog::Import(dialog)) if dialog.serial == serial => Some(dialog),
            _ => None,
        }
    }

    pub fn browse(&mut self) {
        let Some(Dialog::Import(dialog)) = &self.dialog else {
            return;
        };
        let serial = dialog.serial;
        let pick = Arc::clone(&self.platform.pick_file);
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            update(move |app| {
                if let (Ok(Some(path)), Some(dialog)) = (picked, app.import(serial)) {
                    dialog.path = path.display().to_string();
                    dialog.needs_password = false;
                    dialog.error = None;
                }
            })
        });
    }

    pub fn preview_import(&mut self) {
        let Some(Dialog::Import(dialog)) = &mut self.dialog else {
            return;
        };
        let (ImportStep::Choose, Some(file)) = (&dialog.step, dialog.file()) else {
            return;
        };
        let password = (!dialog.password.0.is_empty()).then(|| dialog.password.take());
        dialog.step = ImportStep::Reading;
        dialog.error = None;
        let serial = dialog.serial;
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let read = engine.preview_import(file, password).await;
            update(move |app| {
                let Some(dialog) = app.import(serial) else {
                    return;
                };
                match read {
                    Ok(preview) => dialog.step = ImportStep::Preview(Box::new(preview)),
                    Err(error) => {
                        dialog.step = ImportStep::Choose;
                        dialog.needs_password |= matches!(
                            error,
                            EngineError::Vault(VaultError::PasswordRequired | VaultError::Decrypt)
                        );
                        dialog.error = Some(error.explain());
                    }
                }
            })
        });
    }

    pub fn commit_import(&mut self) {
        let Some(Dialog::Import(dialog)) = &mut self.dialog else {
            return;
        };
        let mut preview = match std::mem::replace(&mut dialog.step, ImportStep::Adding) {
            ImportStep::Preview(preview) => *preview,
            other => {
                dialog.step = other;
                return;
            }
        };
        leave_risky_off(&mut preview.data.settings);
        let (serial, with_settings) = (dialog.serial, dialog.with_settings);
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.commit_import(preview, with_settings).await;
            update(move |app| {
                let summary = app.saved(done);
                app.refetch();
                match (summary, app.import(serial)) {
                    (Some(summary), Some(dialog)) => dialog.step = ImportStep::Done(summary),
                    // The failure is shown by the unsaved banner or a notice.
                    (None, Some(_)) => app.dialog = None,
                    _ => {}
                }
            })
        });
    }

    // ------------------------------------------------------------- settings

    pub fn open_page(&mut self, page: Page) {
        // A value still being typed counts.
        self.commit_settings();
        self.commit_group();
        // A page that is not offered, such as Scripts without an approved
        // host folder, is not somewhere to be.
        let page = if page.offered(self) {
            page
        } else {
            Page::Accounts
        };
        self.page = page;
        self.history.open = false;
        self.games.regions.leave();
        self.groups.recording = false;
        self.row_menu = false;
        self.tools = None;
        self.theme_draft = None;
        self.new_key = Gate::default();
        self.editing = self.settings.clone();
        self.reset_service_page();
        if page == Page::Settings && self.settings_tab == Tab::Backups {
            self.backups = None;
            self.load_backups();
        }
    }

    pub fn open_settings(&mut self, tab: Tab) {
        self.settings_tab = tab;
        self.open_page(Page::Settings);
    }

    /// Saves what the settings pages changed.
    pub fn commit_settings(&mut self) {
        // An empty title would match no window and so close every client.
        let title = &mut self.editing.watch.close_unless_title;
        title.take_if(|title| title.trim().is_empty());
        if self.editing == self.settings {
            return;
        }
        self.settings = self.editing.clone();
        let (engine, settings) = (Arc::clone(&self.engine), self.settings.clone());
        self.change(async move { engine.set_settings(settings).await });
        self.time_presence();
    }

    /// Turning a risky setting on only opens its notice.
    pub fn toggle_risky(&mut self, risk: Risk, on: bool) {
        if on {
            self.dialog = Some(Dialog::Risk(risk));
        } else {
            set_risky(&mut self.editing, risk, false);
            self.commit_settings();
        }
    }

    /// The button on the risk notice.
    pub fn accept_risk(&mut self) {
        if let Some(Dialog::Risk(risk)) = self.dialog {
            self.dialog = None;
            set_risky(&mut self.editing, risk, true);
            self.commit_settings();
        }
    }

    pub fn save_theme(&mut self) {
        if let Some(theme) = self.theme_draft.take() {
            self.editing.theme = theme;
            self.commit_settings();
        }
    }

    // ----------------------------------------------------------------- exit

    /// Saves everything, then lets the window close.
    pub fn start_exit(&mut self) {
        if !matches!(self.phase, Phase::Open) {
            self.may_close = true;
            return;
        }
        if self.exiting {
            return;
        }
        if self.config.changed() {
            self.dialog = Some(Dialog::ConfigUnsaved);
            return;
        }
        if self.script_view.dirty() {
            self.dialog = Some(Dialog::Scripts(crate::view::ScriptDialog::Leave {
                to: crate::view::scripts::LeaveTo::Exit,
            }));
            return;
        }
        if let Some(id) = self.unsavable_draft() {
            self.page = Page::Accounts;
            self.selection.set(id);
            self.save_draft();
            return;
        }
        self.exiting = true;
        self.save_draft();
        self.commit_settings();
        self.commit_group();
        let offer = match self.dialog.take() {
            Some(Dialog::AddAccount(dialog)) => Some(dialog.close()),
            _ => None,
        };
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            if let Some(offer) = offer {
                // Give the cancellation a moment, but never hang on it.
                let _ = tokio::time::timeout(Duration::from_secs(3), offer).await;
            }
            let flushed = engine.close().await;
            update(move |app| match flushed {
                Ok(()) => app.may_close = true,
                Err(error) => {
                    app.exiting = false;
                    app.unsaved = Some(error.explain());
                    app.dialog = Some(Dialog::ExitFailed(error.explain()));
                }
            })
        });
    }

    // ------------------------------------------------------------ measuring

    pub fn probe(&mut self, ctx: &egui::Context, cpu_seconds: Option<f32>) {
        let Some(mut probe) = self.probe.take() else {
            return;
        };
        let request = probe.frame(FrameReport {
            rows: self.rows_shown,
            cpu_seconds,
        });
        self.scroll_to = request.scroll_to;
        if request.scroll_to.is_some() {
            ctx.request_repaint();
        }
        if let Some(scene) = request.open {
            self.open_scene(scene);
            ctx.request_repaint();
        }
        if request.screenshot {
            let (poster, window) = (self.background.poster.clone(), ctx.clone());
            let callback = egui::ScreenshotCallback::new(move |image| {
                poster.post(update(move |app| {
                    if let Some(probe) = &mut app.probe {
                        let pixels: Vec<u8> =
                            image.pixels().iter().flat_map(|p| p.to_array()).collect();
                        probe.screenshot(image.resolution(), &pixels);
                    }
                }));
                window.request_repaint();
            });
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
        }
        if let Some(zoom) = request.zoom {
            ctx.set_zoom_factor(zoom);
        }
        if let Some([width, height]) = request.size {
            let size = egui::vec2(width, height);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
        if request.close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.probe = Some(probe);
    }

    fn open_scene(&mut self, scene: Scene) {
        self.dialog = None;
        self.row_menu = false;
        self.grid = false;
        self.panel_open = false;
        self.search.clear();
        self.selection.clear();
        self.theme_draft = None;
        self.notices.clear();
        let first = self.accounts.first().map(|a| a.id);
        let second = self.accounts.get(2).map(|a| a.id);
        if self.settings.general.hide_usernames && scene != Scene::HideNames {
            self.settings.general.hide_usernames = false;
        }
        self.editing = self.settings.clone();
        self.page = Page::Accounts;
        match scene {
            Scene::Accounts => {}
            Scene::Details => {
                if let Some(id) = second {
                    self.selection.set(id);
                    self.panel_open = true;
                }
            }
            Scene::Faces => {
                self.grid = true;
                if let Some(id) = second {
                    self.selection.set(id);
                }
            }
            Scene::Search => self.search = "no such account".to_owned(),
            Scene::Menu => {
                // A row near the top, so that the menu has an anchor on screen.
                if let Some(&id) = self.visible().get(1) {
                    self.selection.set(id);
                }
                self.native_menu.inside = true;
                self.row_menu = true;
            }
            Scene::HideNames => self.settings.general.hide_usernames = true,
            Scene::Refused => {
                let visible = self.visible();
                for &id in visible.iter().take(3) {
                    self.selection.click(id, true, false, &visible);
                }
                "1818".clone_into(&mut self.launch.game);
                self.launch_selected();
            }
            Scene::Cookie => self.open_cookie(None),
            Scene::QuickLogin => {
                if let Some(id) = first {
                    self.open_quick_login(id);
                }
            }
            Scene::QuickLoginConfirm => {
                if let Some(id) = first {
                    self.open_quick_login(id);
                    if let Some(Dialog::QuickLogin(dialog)) = &mut self.dialog {
                        "FAKE12".clone_into(&mut dialog.code.0);
                    }
                    self.look_up();
                }
            }
            Scene::AddAccount => self.open_add_account(),
            Scene::Import => self.open_import(),
            Scene::Remove => {
                if let Some(id) = first {
                    self.selection.set(id);
                    self.ask_remove();
                }
            }
            Scene::General => self.open_settings(Tab::General),
            Scene::MultiInstance => self.open_settings(Tab::MultiInstance),
            Scene::MultiInstanceRisk => {
                self.open_settings(Tab::MultiInstance);
                self.toggle_risky(Risk::MultiInstance, true);
            }
            Scene::LocalApi => self.open_settings(Tab::LocalApi),
            Scene::Themes => self.open_settings(Tab::Themes),
            Scene::LightTheme => {
                self.open_settings(Tab::Themes);
                self.theme_draft = Some(theme::light());
            }
            Scene::Backups => self.open_settings(Tab::Backups),
            Scene::Password => self.open_settings(Tab::Password),
            Scene::Running => self.open_page(Page::Running),
            Scene::CloseAll => {
                self.open_page(Page::Running);
                self.dialog = Some(Dialog::CloseAll);
            }
            Scene::Notices => {
                self.warn("zz_two could not be launched.", "Check its game.");
                self.info("Accounts in the launch queue: 6.");
                let text = explanation(
                    "Several clients need multi-instance.",
                    "Turn it on in the settings.",
                );
                let action = Some(NoticeAction::MultiInstance);
                self.act_notice(Severity::Warning, text, action);
            }
            Scene::GroupStarting => {
                self.open_page(Page::Groups);
                if let Some(group) = self.all_groups().pop() {
                    self.select_group(group.clone());
                    self.launch_group(group);
                }
            }
            Scene::Games => self.open_page(Page::Games),
            Scene::GameServers | Scene::GameFind => {
                self.open_page(Page::Games);
                if let Some(id) = first {
                    self.selection.set(id);
                }
                let find = scene == Scene::GameFind;
                let tab = if find {
                    GameTab::Find
                } else {
                    GameTab::Servers
                };
                if let Some(JoinTarget::Place { place }) =
                    self.favourites.first().map(|f| f.target.clone())
                {
                    self.show_game(place, tab);
                    if find {
                        "FakeUser002".clone_into(&mut self.games.player);
                        self.find_in_game();
                    }
                }
            }
            Scene::Tools | Scene::ToolsPassword => {
                if let Some(id) = second {
                    self.selection.set(id);
                    self.open_tools(id);
                    if scene == Scene::ToolsPassword {
                        self.open_password_tool();
                    }
                }
            }
            Scene::Launching => self.open_settings(Tab::Launching),
            Scene::Watcher => self.open_settings(Tab::Watcher),
            Scene::Notifications => self.open_settings(Tab::Notifications),
            Scene::Captcha => self.open_settings(Tab::Captcha),
            Scene::Proxies => self.open_settings(Tab::Proxies),
            Scene::Remote => self.open_settings(Tab::Remote),
            Scene::About => self.open_settings(Tab::About),
            Scene::WindowSettings => self.open_settings(Tab::Windows),
            Scene::Privacy => self.open_settings(Tab::Privacy),
            Scene::Config => self.open_settings(Tab::Config),
            Scene::ErrorReport => {
                self.open_settings(Tab::About);
                self.open_error_report();
            }
            Scene::Palette => self.open_palette(),
            Scene::Groups => self.open_page(Page::Groups),
            Scene::ServerPools | Scene::AddServer => {
                self.open_page(Page::Groups);
                self.groups.tab = GroupTab::Pools;
                if scene == Scene::AddServer
                    && let Some(pool) = self.groups.data.pools.first()
                {
                    let form = ServerForm::new(pool.id, pool.servers.last());
                    self.dialog = Some(Dialog::Groups(GroupDialog::Server(form)));
                }
            }
            Scene::Schedules => self.open_page(Page::Schedules),
            Scene::Goals => {
                self.open_page(Page::Schedules);
                self.schedule.goals.reveal = true;
            }
            Scene::Scripts => {
                self.open_settings(Tab::Scripts);
                self.find_hosts();
            }
            Scene::RemoveFinished => {
                self.open_page(Page::Schedules);
                self.ask_remove_finished();
            }
            Scene::RenewCode => {
                self.open_page(Page::Games);
                if let Some(id) = first {
                    self.selection.set(id);
                    if let Some(JoinTarget::Place { place }) =
                        self.favourites.first().map(|f| f.target.clone())
                    {
                        self.show_game(place, GameTab::Private);
                        self.dialog = Some(Dialog::Schedule(ScheduleDialog::RenewCode {
                            account: id,
                            server: 1,
                            name: "Sample private server".to_owned(),
                        }));
                    }
                }
            }
            Scene::Browser => self.open_browser_sign_in(None),
            Scene::CopyCookie => {
                if let Some(id) = first {
                    self.selection.set(id);
                    self.dialog = Some(Dialog::Secret(id, SecretKind::Cookie));
                }
            }
        }
    }
}

fn explanation(message: &str, next_step: &str) -> Explanation {
    Explanation {
        message: message.to_owned(),
        next_step: next_step.to_owned(),
    }
}

/// The key the gate asks for. `twice` when the password is new.
fn new_key(gate: &mut Gate, twice: bool) -> Result<VaultKey, Explanation> {
    if twice && !gate.use_password {
        gate.password.clear();
        gate.confirm.clear();
        return Ok(VaultKey::WindowsUser);
    }
    if gate.password.0.is_empty() {
        return Err(explanation("The password is empty.", "Type a password."));
    }
    if twice && gate.password.0 != gate.confirm.0 {
        return Err(explanation(
            "The two passwords differ.",
            "Type the same password in both fields.",
        ));
    }
    gate.confirm.clear();
    Ok(VaultKey::Password(gate.password.take()))
}

fn set_risky(settings: &mut Settings, risk: Risk, on: bool) {
    match risk {
        Risk::MultiInstance => {
            settings.launch.multi_instance = on;
            settings.launch.multi_instance_risk_accepted |= on;
        }
        Risk::CookieFile => settings.launch.hold_client_cookie_file = on,
        Risk::AutoRefresh => {
            settings.general.auto_refresh_cookies = on;
            settings.general.auto_refresh_risk_accepted |= on;
        }
        Risk::LocalApi => settings.api.enabled = on,
        Risk::Captcha => {
            settings.captcha.enabled = on;
            settings.captcha.notice_accepted |= on;
        }
        Risk::Solver => {
            settings.captcha.third_party = on;
            settings.captcha.third_party_notice_accepted |= on;
        }
        Risk::RemoveFinished => settings.general.remove_finished = on,
        Risk::MemoryScan => {
            settings.memory.enabled = on;
            settings.memory.notice_accepted |= on;
        }
        Risk::Remote => {
            let remote = &mut settings.remote;
            // What one server was allowed is not handed to another.
            if on && remote.accepted_endpoint.as_ref() != Some(&remote.endpoint) {
                remote.leave_off();
                remote.accepted_endpoint = Some(remote.endpoint.clone());
            }
            remote.enabled = on;
        }
        Risk::RemoteScripts => {
            let scopes = &mut settings.remote.scopes;
            scopes.retain(|s| *s != RemoteScope::Scripts);
            if on {
                scopes.push(RemoteScope::Scripts);
            }
        }
        Risk::RemoteCookies => {
            let scopes = &mut settings.remote.scopes;
            scopes.retain(|s| *s != RemoteScope::ReadCookies);
            if on {
                scopes.push(RemoteScope::ReadCookies);
            }
        }
        Risk::RemotePower => settings.remote.allow_power = on,
        Risk::Proxies => {
            settings.proxies.enabled = on;
            settings.proxies.notice_accepted |= on;
        }
        Risk::Privacy => {
            settings.privacy.enabled = on;
            settings.privacy.notice_accepted |= on;
            if !on {
                // Each is asked about again.
                settings.privacy.reset_install_ids = false;
                settings.privacy.close_tray = false;
            }
        }
        Risk::InstallIds => settings.privacy.reset_install_ids = on,
        Risk::KeepAwake => {
            settings.power.keep_awake = on;
            settings.power.notice_accepted |= on;
        }
        Risk::AccountScripts => {
            settings.scripts.per_account = on;
            settings.scripts.per_account_accepted |= on;
            if !on {
                settings.scripts.per_account_accepted = false;
            }
        }
        Risk::CloseTray => {
            settings.privacy.close_tray = on;
            settings.privacy.close_tray_accepted |= on;
        }
        Risk::ClientPath => settings.launch.client_path_accepted = on,
        Risk::Unlocker => {
            settings.unlocker.enabled = on;
            settings.unlocker.notice_accepted |= on;
        }
        Risk::Reports => {
            settings.reports.enabled = on;
            settings.reports.notice_accepted |= on;
        }
        Risk::Regions => {
            settings.regions.enabled = on;
            settings.regions.notice_accepted |= on;
        }
        Risk::Tracker => accept(&mut settings.scripts.tracker, on),
        Risk::GameChange => accept(&mut settings.scripts.game_change, on),
        Risk::ReadCookies => {
            settings.api.scopes.retain(|s| *s != ApiScope::ReadCookies);
            if on {
                settings.api.scopes.push(ApiScope::ReadCookies);
            }
        }
    }
}

/// A remote script is on for the address the notice showed, and no other.
fn accept(loader: &mut RemoteLoader, on: bool) {
    loader.accepted_url = on.then(|| loader.url.clone());
}

/// Imported settings never turn on what needs a notice first.
pub(crate) fn leave_risky_off(settings: &mut Settings) {
    settings.leave_risky_off();
}
