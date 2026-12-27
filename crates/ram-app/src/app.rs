//! Application state and the actions on it. Drawing is in `view`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;
use ram_core::settings::{ApiScope, Settings, Theme};
use ram_core::traits::{Backup, VaultKey};
use ram_core::{
    Account, AccountId, Event, Explain, Explanation, SecretString, SessionHealth, Severity, UserId,
    VaultError, roblox::PresenceKind,
};
use ram_engine::{Engine, EngineError};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

use crate::account_list::{
    DropTarget, Selection, ViewSort, alphabetical, drop_accounts, shown_name,
};
use crate::background::{Background, update};
use crate::dialog::{CookieEntry, Dialog, Gate, Import, ImportStep, Restore, Risk};
use crate::draft::Draft;
use crate::{FrameReport, Probe, Scene, theme};

const MIN_PRESENCE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_NOTICES: usize = 4;

/// What the app needs from the desktop, replaced in tests.
pub(crate) struct Platform {
    pub clipboard: Box<dyn FnMut() -> Option<SecretString>>,
    /// Blocks until the user chose a file or gave up.
    pub pick_file: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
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
        }
    }
}

pub(crate) enum Phase {
    Checking,
    CheckFailed(Explanation),
    Create(Gate),
    Unlock(Gate),
    Open,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    General,
    MultiInstance,
    LocalApi,
    Themes,
    Backups,
    Password,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Accounts,
    Settings(Tab),
}

pub(crate) struct Notice {
    pub severity: Severity,
    pub text: Explanation,
}

pub(crate) struct App {
    pub engine: Arc<Engine>,
    pub background: Background,
    pub platform: Platform,
    pub probe: Option<Box<dyn Probe>>,

    pub phase: Phase,
    pub page: Page,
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
    pub presence: HashMap<UserId, PresenceKind>,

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
    pub open_menu: bool,

    pub backups: Option<Vec<Backup>>,
    pub new_key: Gate,

    pub notices: Vec<Notice>,
    /// Set while changes are in memory only.
    pub unsaved: Option<Explanation>,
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
            phase: Phase::Checking,
            page: Page::Accounts,
            dialog: None,
            serial: 0,
            accounts: Vec::new(),
            settings: Settings::default(),
            editing: Settings::default(),
            theme_draft: None,
            applied_theme: None,
            health: HashMap::new(),
            presence: HashMap::new(),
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
            open_menu: false,
            backups: None,
            new_key: Gate::default(),
            notices: Vec::new(),
            unsaved: None,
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
        self.notices.retain(|n| n.text != text);
        self.notices.push(Notice { severity, text });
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
        match event {
            Event::DataChanged => self.refetch(),
            Event::Health { account, health } => {
                self.health.insert(account, health);
            }
            Event::Presence { presences } => {
                self.presence
                    .extend(presences.into_iter().map(|p| (p.user, p.kind)));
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
            // Launching and watching are not part of this window yet.
            Event::Launch { .. }
            | Event::QueuePaused { .. }
            | Event::Instance { .. }
            | Event::InstanceGone { .. } => {}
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
        self.selection.retain(&self.accounts);
        if let Some(draft) = &self.draft {
            match self.accounts.iter().find(|a| a.id == draft.id) {
                Some(account) if !draft.is_changed() => self.draft = Some(Draft::new(account)),
                Some(_) => {}
                None => self.draft = None,
            }
        }
        self.time_presence();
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
                Err(error) => app.phase = Phase::CheckFailed(error.explain()),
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
                Ok(()) => {
                    app.phase = Phase::Open;
                    app.refetch();
                }
                Err(error) => {
                    if let Phase::Create(gate) | Phase::Unlock(gate) = &mut app.phase {
                        gate.busy = false;
                        gate.error = Some(error.explain());
                    }
                }
            })
        });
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
                    app.report(&error);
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

    /// Keeps the side panel on the single selected account. Changes to the one
    /// left behind are saved, not dropped.
    pub fn follow_selection(&mut self) {
        let wanted = self.selection.only();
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
            let mut result = Ok(());
            for id in ids {
                let group = group.clone();
                result = engine
                    .edit_account(id, |a| a.group = group)
                    .await
                    .and(result);
            }
            result
        });
    }

    pub fn drop_on(&mut self, moving: &[AccountId], target: &DropTarget) {
        let grouped = self.settings.general.show_groups;
        let Some(change) = drop_accounts(&self.accounts, moving, target, grouped) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.change(async move {
            let mut result = Ok(());
            for (id, group) in change.regroup {
                result = engine
                    .edit_account(id, |a| a.group = group)
                    .await
                    .and(result);
            }
            engine.reorder_accounts(&change.order).await.and(result)
        });
    }

    pub fn sort_by_name(&mut self) {
        let order = alphabetical(&self.accounts);
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.reorder_accounts(&order).await });
    }

    pub fn ask_remove(&mut self) {
        let ids = self.selected();
        if !ids.is_empty() {
            self.dialog = Some(Dialog::Remove(ids));
        }
    }

    pub fn remove(&mut self, ids: Vec<AccountId>) {
        self.draft = None;
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.remove_accounts(&ids).await });
    }

    pub fn check_health(&mut self, ids: Vec<AccountId>) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let checked = engine.check_health(&ids).await;
            update(move |app| {
                if let Err(error) = checked {
                    app.report(&error);
                }
            })
        });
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

    pub fn submit_cookie(&mut self) {
        let Some(Dialog::Cookie(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.busy || dialog.cookie.0.trim().is_empty() {
            return;
        }
        dialog.busy = true;
        dialog.error = None;
        let pasted = dialog.cookie.take();
        let cookie = SecretString::from(pasted.expose().trim());
        let (serial, account) = (dialog.serial, dialog.account);
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = match account {
                Some(id) => engine.sign_in_again(id, cookie).await.map(|()| id),
                None => engine.add_by_cookie(cookie).await,
            };
            update(move |app| {
                let open = matches!(&app.dialog, Some(Dialog::Cookie(d)) if d.serial == serial);
                match done {
                    Err(error) if !matches!(error, EngineError::Vault(_)) => {
                        if let Some(Dialog::Cookie(dialog)) = &mut app.dialog
                            && open
                        {
                            dialog.busy = false;
                            dialog.error = Some(error.explain());
                        } else {
                            app.report(&error);
                        }
                    }
                    done => {
                        if open {
                            app.dialog = None;
                        }
                        if let Some(id) = app.saved(done) {
                            app.selection.set(id);
                        }
                        app.refetch();
                    }
                }
            })
        });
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
        self.page = page;
        self.theme_draft = None;
        self.new_key = Gate::default();
        self.editing = self.settings.clone();
        if page == Page::Settings(Tab::Backups) {
            self.backups = None;
            self.load_backups();
        }
    }

    /// Saves what the settings pages changed.
    pub fn commit_settings(&mut self) {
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
        if let Some(id) = self.unsavable_draft() {
            self.page = Page::Accounts;
            self.selection.set(id);
            self.save_draft();
            return;
        }
        self.exiting = true;
        self.save_draft();
        self.commit_settings();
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
            let flushed = engine.flush().await;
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
        if request.close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.probe = Some(probe);
    }

    fn open_scene(&mut self, scene: Scene) {
        self.dialog = None;
        self.open_menu = false;
        self.search.clear();
        self.selection.clear();
        self.theme_draft = None;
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
                }
            }
            Scene::Search => self.search = "no such account".to_owned(),
            Scene::Menu => {
                // A row near the top, so that the menu has an anchor on screen.
                if let Some(&id) = self.visible().get(1) {
                    self.selection.set(id);
                }
                self.open_menu = true;
            }
            Scene::HideNames => self.settings.general.hide_usernames = true,
            Scene::QuickLogin => {
                if let Some(id) = first {
                    self.open_quick_login(id);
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
            Scene::General => self.open_page(Page::Settings(Tab::General)),
            Scene::MultiInstance => self.open_page(Page::Settings(Tab::MultiInstance)),
            Scene::MultiInstanceRisk => {
                self.open_page(Page::Settings(Tab::MultiInstance));
                self.toggle_risky(Risk::MultiInstance, true);
            }
            Scene::LocalApi => self.open_page(Page::Settings(Tab::LocalApi)),
            Scene::Themes => self.open_page(Page::Settings(Tab::Themes)),
            Scene::LightTheme => {
                self.open_page(Page::Settings(Tab::Themes));
                self.theme_draft = Some(theme::light());
            }
            Scene::Backups => self.open_page(Page::Settings(Tab::Backups)),
            Scene::Password => self.open_page(Page::Settings(Tab::Password)),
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
        Risk::LocalApi => settings.api.enabled = on,
        Risk::ReadCookies => {
            settings.api.scopes.retain(|s| *s != ApiScope::ReadCookies);
            if on {
                settings.api.scopes.push(ApiScope::ReadCookies);
            }
        }
    }
}

/// Imported settings never turn on what needs a notice first.
fn leave_risky_off(settings: &mut Settings) {
    for risk in [
        Risk::MultiInstance,
        Risk::CookieFile,
        Risk::LocalApi,
        Risk::ReadCookies,
    ] {
        set_risky(settings, risk, false);
    }
    settings.launch.multi_instance_risk_accepted = false;
}
