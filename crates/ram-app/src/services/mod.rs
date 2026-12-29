//! What runs behind the window: the local API, updates, notifications, the
//! tray icon, hotkeys and starting with Windows. Each follows the settings.
//!
//! A [`Services`] without parts, as tests and the demo have it, does nothing.

mod api;
mod autostart;
mod completion;
pub(crate) mod hardware;
pub(crate) mod hotkeys;
pub(crate) mod instance;
mod notify;
pub(crate) mod region;
mod region_pick;
pub(crate) mod remote;
pub(crate) mod shell;
pub(crate) mod system;
mod update;

#[cfg(test)]
mod system_tests;
#[cfg(test)]
mod tests;

use crate::account_list::all_group_names;
use ram_core::account::GroupKey;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eframe::egui;
use ram_core::StatusCounts;
use ram_core::{Explain, Explanation, SecretString, Severity};
use ram_engine::Notifier;
use ram_update::Installed;
use time::OffsetDateTime;
use tokio::task::JoinHandle;

pub(crate) use api::{ApiServer, ApiStatus, CookieRead};
pub(crate) use update::{Found, Source};

use self::autostart::Autostart;
use self::shell::{Action, Desktop, DesktopEvent, Tray};
use crate::app::{App, NoticeAction, Phase, Tab};
use crate::background::update as apply;
use crate::dialog::SecretInput;

/// Where the real app lives, which the services need.
#[derive(Clone, Debug)]
pub struct Host {
    /// Suigin's data folder.
    pub data_folder: PathBuf,
    /// The running program.
    pub exe: PathBuf,
    /// Why no log is being written, to be told to the user.
    pub log_problem: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        notes: String,
    },
    Installing,
    Installed,
    Failed(Explanation),
}

/// What the Local API, Notifications and Launching pages remember.
#[derive(Default)]
pub(crate) struct PageState {
    /// The token, while the user asked to see it.
    pub token: Option<SecretString>,
    pub has_token: bool,
    /// The address being typed.
    pub webhook: SecretInput,
    pub has_webhook: bool,
    pub webhook_error: Option<Explanation>,
    pub captcha: crate::view::settings::captcha::Typed,
    pub reports: crate::view::settings::reports::Typed,
    pub proxies: crate::view::settings::proxies::Typed,
    pub privacy: crate::view::settings::privacy::State,
    pub remote: crate::view::settings::remote::State,
    /// `None` while the log is read.
    pub cookie_reads: Option<Vec<CookieRead>>,
    /// `None` until the About page has asked.
    pub pc: Option<hardware::Pc>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Window {
    #[default]
    Shown,
    /// Minimised into the tray.
    Hidden,
    /// Asked back, but Windows still reports it minimised.
    Restoring,
}

pub(crate) type CopySecret = Arc<dyn Fn(SecretString) -> bool + Send + Sync>;
pub(crate) type PickFile = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

#[derive(Default)]
pub(crate) struct Services {
    pub desktop: Option<Arc<dyn Desktop>>,
    pub notifier: Option<Arc<dyn Notifier>>,
    pub autostart: Option<(Arc<dyn Autostart>, PathBuf)>,
    pub api: Option<ApiServer>,
    pub remote: Option<remote::Channel>,
    /// Where the running program is.
    pub app_folder: Option<PathBuf>,
    pub updates: Option<Arc<dyn Source>>,
    /// Puts a secret on the clipboard, kept out of its history.
    pub copy: Option<CopySecret>,
    /// Chooses the folder of the FPS unlocker. Blocks until the user is done.
    pub pick_folder: Option<PickFile>,
    /// Chooses a client settings file. Blocks until the user is done.
    pub pick_file: Option<PickFile>,
    /// Chooses a place list to read, and where to write one. Both block.
    pub pick_places: Option<PickFile>,
    pub save_places: Option<PickFile>,
    pub pick_helper: Option<PickFile>,
    pub pick_client: Option<PickFile>,
    pub data_folder: Option<PathBuf>,
    /// Start the program again after it closed.
    pub restart: Arc<AtomicBool>,

    pub api_status: ApiStatus,
    pub update: UpdateState,
    pub page: PageState,

    autostart_wanted: Arc<Mutex<bool>>,
    autostart_applied: Option<bool>,
    update_timer: Option<JoinHandle<()>>,
    report_timer: Option<JoinHandle<()>>,
    /// The raw names of the groups, for the tray.
    groups: Vec<String>,
    /// Those the tray can launch: the ones with an account in them.
    tray_groups: Vec<String>,
    /// The hotkeys as last registered.
    hotkeys: Vec<(Action, String)>,
    tray: Option<Tray>,
    /// The window title last asked for.
    title: String,
    window: Window,
    show_wanted: bool,
    exit_wanted: bool,
}

impl Drop for Services {
    fn drop(&mut self) {
        for timer in [self.update_timer.take(), self.report_timer.take()]
            .into_iter()
            .flatten()
        {
            timer.abort();
        }
        if let Some(desktop) = &self.desktop {
            desktop.shutdown();
        }
    }
}

const ONE_HOUR: Duration = Duration::from_secs(60 * 60);
/// Between two posts of error reports, so at most two a minute.
const REPORT_EVERY: Duration = Duration::from_secs(30);
const TEST_TEXT: &str = "This is a test notification.";

fn explanation(message: &str, next_step: &str) -> Explanation {
    Explanation {
        message: message.to_owned(),
        next_step: next_step.to_owned(),
    }
}

impl App {
    /// Connects the real services. Call once, after [`App::attach`].
    pub fn start_services(&mut self, host: Host) {
        self.tell_log_problem(host.log_problem.as_deref());
        let desktop = shell::Windows::start().map(|d| Arc::new(d) as Arc<dyn Desktop>);
        if let Some(desktop) = &desktop {
            let poster = self.background.poster.clone();
            desktop.listen(Box::new(move |event| {
                poster.post(apply(move |app| app.on_desktop(event)));
            }));
            let notifier = Arc::new(notify::Outside::new(Arc::clone(desktop)));
            let _inside = self.background.runtime.enter();
            self.engine.notify_with(notifier.clone());
            self.engine.run_timed_switches();
            self.services.notifier = Some(notifier);
        }
        self.services.desktop = desktop;

        let poster = self.background.poster.clone();
        self.services.api = Some(ApiServer::new(
            Arc::clone(&self.engine),
            &self.background.runtime,
            host.data_folder.join("logs").join("api-audit.log"),
            move |status| {
                poster.post(apply(move |app| app.on_api_status(status)));
            },
        ));
        let poster = self.background.poster.clone();
        self.services.remote = Some(remote::Channel::new(
            Arc::clone(&self.engine),
            &self.background.runtime,
            host.data_folder.join("logs"),
            move |report| {
                poster.post(apply(move |app| app.on_remote(report)));
            },
        ));
        self.services.app_folder = host.exe.parent().map(std::path::Path::to_path_buf);
        self.services.updates =
            update::Signed::new(host.exe.clone()).map(|s| Arc::new(s) as Arc<dyn Source>);
        self.services.autostart = Some((Arc::new(autostart::RunKey::user()), host.exe));
        self.services.data_folder = Some(host.data_folder);
        self.services.copy = Some(Arc::new(|secret| {
            use arboard::SetExtWindows;
            arboard::Clipboard::new()
                .and_then(|mut clipboard| {
                    clipboard
                        .set()
                        .exclude_from_cloud()
                        .exclude_from_history()
                        .exclude_from_monitoring()
                        .text(secret.expose())
                })
                .is_ok()
        }));
        self.services.pick_folder = Some(Arc::new(|| {
            rfd::FileDialog::new()
                .set_title("Choose the folder of the FPS unlocker")
                .pick_folder()
        }));
        self.services.pick_file = Some(Arc::new(|| {
            rfd::FileDialog::new()
                .set_title("Choose a client settings file")
                .add_filter("Client settings", &["json"])
                .pick_file()
        }));
        let places = |title: &str| {
            rfd::FileDialog::new()
                .set_title(title)
                .add_filter("Place list", &["json"])
        };
        self.services.pick_helper = Some(Arc::new(|| {
            rfd::FileDialog::new()
                .set_title("Choose the multi-instance helper program")
                .add_filter("Programs", &["exe"])
                .pick_file()
        }));
        self.engine
            .locate_with(Arc::new(region_pick::GroupRegions::default()));
        self.services.pick_client = Some(Arc::new(|| {
            rfd::FileDialog::new()
                .set_title("Choose RobloxPlayerBeta.exe")
                .add_filter("Programs", &["exe"])
                .pick_file()
        }));
        self.services.pick_places =
            Some(Arc::new(move || places("Choose a place list").pick_file()));
        self.services.save_places = Some(Arc::new(move || {
            places("Save the place list")
                .set_file_name("places.json")
                .save_file()
        }));
    }

    pub(crate) fn on_remote(&mut self, report: remote::Report) {
        match report {
            remote::Report::State(state) => {
                self.services.page.remote.status = state.map(remote::words);
            }
            remote::Report::Failed(why) => self.services.page.remote.status = Some(why),
            remote::Report::CookiesRead(accounts) => {
                let text = explanation(
                    &format!("A remote command read the cookies of {accounts} account(s)."),
                    "See Settings, Remote. Turn off Read cookies there if you did not expect it.",
                );
                self.act_notice(Severity::Warning, text, None);
                if self.settings_tab == Tab::Remote {
                    self.load_remote_cookie_reads();
                }
            }
            remote::Report::Power(ram_server::PowerAction::Cancel) => {
                self.notices
                    .retain(|n| n.action != Some(NoticeAction::CancelPower));
            }
            remote::Report::Power(action) => {
                let what = match action {
                    ram_server::PowerAction::Restart => "restart",
                    _ => "shut down",
                };
                let seconds = ram_server::POWER_DELAY_SECONDS;
                let text = explanation(
                    &format!("A remote command will {what} this PC in {seconds} seconds."),
                    "Cancel it here, or run shutdown /a.",
                );
                self.services.show_wanted = true;
                self.act_notice(Severity::Error, text, Some(NoticeAction::CancelPower));
            }
        }
    }

    pub(crate) fn cancel_power(&mut self) {
        use ram_server::{Power, PowerAction, WindowsPower};
        if WindowsPower.run(PowerAction::Cancel).is_ok() {
            if let Some(remote) = &self.services.remote {
                remote.power_cancelled();
            }
        } else {
            self.warn(
                "The restart or shutdown could not be cancelled.".to_owned(),
                "Run shutdown /a in a terminal now.",
            );
        }
    }

    pub(crate) fn tell_log_problem(&mut self, problem: Option<&str>) {
        if let Some(why) = problem {
            self.warn(
                format!("Suigin cannot write its log file: {why}"),
                "Check that %LOCALAPPDATA%\\suigin\\logs can be written to, then restart Suigin.",
            );
        }
    }

    /// Brings every service in line with the saved settings.
    pub fn sync_services(&mut self) {
        // A change on its way to the engine is not there yet.
        if self.background.writing.load(Ordering::SeqCst) != 0 {
            return;
        }
        // Fails while the vault is locked.
        let Ok(grouping) = self.engine.grouping() else {
            return;
        };
        self.services.page.has_webhook = self.engine.has_discord_webhook().unwrap_or(false);
        self.services.page.has_token = matches!(self.engine.api_token(), Ok(Some(_)));
        if let Some(api) = &self.services.api {
            let settings = &self.settings.api;
            api.set(settings.enabled.then_some(settings.port));
        }
        let endpoint = &self.settings.remote.endpoint;
        self.services.page.remote.has_token =
            matches!(self.engine.remote_token(endpoint), Ok(Some(_)));
        if let Some(remote) = &self.services.remote {
            remote.set(&self.settings.remote);
        }
        self.sync_autostart();
        self.sync_update_timer();
        self.sync_report_timer();
        self.services.groups = all_group_names(&self.accounts, &grouping);
        let accounts = &self.accounts;
        let used = |group: &&String| accounts.iter().any(|a| a.is_in(group));
        self.services.tray_groups = self.services.groups.iter().filter(used).cloned().collect();
        let hotkeys: Vec<(Action, String)> = self
            .services
            .groups
            .iter()
            .filter_map(|group| {
                let hotkey = grouping.config(group)?.hotkey.clone()?;
                Some((Action::Launch(group.clone()), hotkey))
            })
            .filter(|(_, text)| !text.is_empty())
            // After the groups', which keep their keys.
            .chain(system::wanted(&self.settings.system))
            .collect();
        if self.services.hotkeys != hotkeys {
            self.register(hotkeys);
        }
    }

    fn register(&mut self, hotkeys: Vec<(Action, String)>) {
        let Some(desktop) = self.services.desktop.clone() else {
            return;
        };
        self.services.hotkeys = hotkeys;
        let mut keys = Vec::new();
        let mut unreadable = Vec::new();
        for (action, text) in &self.services.hotkeys {
            match hotkeys::parse(text) {
                Some(key) if system::taken(action, key, &keys) => unreadable.push(action.clone()),
                Some(key) => keys.push((action.clone(), key)),
                None => unreadable.push(action.clone()),
            }
        }
        desktop.hotkeys(keys);
        self.refused(&unreadable);
    }

    fn refused(&mut self, actions: &[Action]) {
        for action in actions {
            let registered = self.services.hotkeys.iter().find(|h| h.0 == *action);
            let Some(text) = registered.map(|h| h.1.clone()) else {
                continue;
            };
            if let Some(what) = system::words(action) {
                self.warn(
                    format!("The hotkey {text} for {what} does not work."),
                    "Another program or a group may use it. Change it in Settings, Windows.",
                );
            } else if let Action::Launch(group) = action {
                let name = GroupKey::parse(group).name;
                self.warn(
                    format!("The hotkey {text} of group {name} does not work."),
                    "Another program may use it. Choose a different one for the group.",
                );
            }
        }
    }

    fn sync_autostart(&mut self) {
        let wanted = self.settings.general.start_with_windows;
        let Some((autostart, exe)) = &self.services.autostart else {
            return;
        };
        if self.services.autostart_applied == Some(wanted) {
            return;
        }
        self.services.autostart_applied = Some(wanted);
        let (autostart, exe) = (Arc::clone(autostart), exe.clone());
        let latest = Arc::clone(&self.services.autostart_wanted);
        *latest.lock().unwrap_or_else(PoisonError::into_inner) = wanted;
        self.background.read(async move {
            let done = tokio::task::spawn_blocking(move || {
                // Under the lock and reading the latest wish, so that quick
                // switching cannot end on an older one.
                let wanted = latest.lock().unwrap_or_else(PoisonError::into_inner);
                autostart::apply(&*autostart, *wanted, &exe)
            })
            .await;
            apply(move |app| {
                if let Ok(Err(error)) = done {
                    app.services.autostart_applied = None;
                    app.warn(
                        format!("Start with Windows could not be changed: {error}."),
                        "Check the startup apps in Windows settings, then try the switch again.",
                    );
                }
            })
        });
    }

    fn sync_update_timer(&mut self) {
        let wanted = self.services.updates.is_some() && self.settings.general.check_for_updates;
        if wanted == self.services.update_timer.is_some() {
            return;
        }
        if let Some(timer) = self.services.update_timer.take() {
            timer.abort();
            return;
        }
        let poster = self.background.poster.clone();
        self.services.update_timer = Some(self.background.runtime.spawn(async move {
            loop {
                poster.post(apply(|app| app.check_for_updates(false)));
                tokio::time::sleep(ONE_HOUR).await;
            }
        }));
    }

    fn sync_report_timer(&mut self) {
        let wanted = self.services.notifier.is_some() && self.settings.reports.on();
        if wanted == self.services.report_timer.is_some() {
            return;
        }
        if let Some(timer) = self.services.report_timer.take() {
            timer.abort();
            return;
        }
        // Only what happens from now on is sent.
        let _ = crate::report::take_unsent();
        let engine = Arc::clone(&self.engine);
        self.services.report_timer = Some(self.background.runtime.spawn(async move {
            let windows = hardware::windows_build();
            loop {
                tokio::time::sleep(REPORT_EVERY).await;
                let entries = crate::report::take_unsent();
                if !entries.is_empty() {
                    // A batch that cannot be sent is dropped.
                    engine
                        .send_report(&crate::report::batch(&windows, &entries))
                        .await;
                }
            }
        }));
    }

    pub(crate) fn choose_unlocker_folder(&mut self) {
        let Some(pick) = self.services.pick_folder.clone() else {
            return;
        };
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            apply(move |app| {
                if let Ok(Some(path)) = picked {
                    app.editing.unlocker.folder = Some(path);
                    app.commit_settings();
                }
            })
        });
    }

    /// `asked` is the button; otherwise at most once a day, and without the
    /// version the user skipped.
    pub fn check_for_updates(&mut self, asked: bool) {
        let Some(source) = self.services.updates.clone() else {
            return;
        };
        if matches!(
            self.services.update,
            UpdateState::Checking | UpdateState::Installing | UpdateState::Installed
        ) {
            return;
        }
        let skipped = (!asked)
            .then(|| self.settings.general.skipped_version.clone())
            .flatten();
        let stamp = (!asked)
            .then(|| self.services.data_folder.clone())
            .flatten()
            .map(|folder| folder.join("update-check"));
        if asked {
            self.services.update = UpdateState::Checking;
        }
        self.background.read(async move {
            if let Some(stamp) = stamp {
                let now = OffsetDateTime::now_utc();
                let due = tokio::task::spawn_blocking(move || update::due(&stamp, now)).await;
                if !matches!(due, Ok(true)) {
                    return apply(|_| {});
                }
            }
            let found = source.check(skipped).await;
            apply(move |app| match found {
                Ok(Found::Nothing) => app.services.update = UpdateState::UpToDate,
                Ok(Found::Offer { version, notes }) => {
                    if !asked {
                        let text = explanation(
                            &format!("Suigin {version} is available."),
                            "Nothing is installed until you press Install.",
                        );
                        app.act_notice(Severity::Info, text, Some(NoticeAction::Update));
                    }
                    app.services.update = UpdateState::Available { version, notes };
                }
                Err(why) => app.services.update = UpdateState::Failed(why),
            })
        });
    }

    pub fn install_update(&mut self) {
        let Some(source) = self.services.updates.clone() else {
            return;
        };
        if !matches!(self.services.update, UpdateState::Available { .. }) {
            return;
        }
        self.services.update = UpdateState::Installing;
        self.background.read(async move {
            let done = source.install().await;
            apply(move |app| match done {
                // The installer starts the app again itself.
                Ok(Installed::InstallerStarted) => {
                    app.services.update = UpdateState::Installed;
                    app.start_exit();
                }
                Ok(Installed::RestartNeeded) => {
                    app.services.update = UpdateState::Installed;
                    app.restart();
                }
                Err(why) => app.services.update = UpdateState::Failed(why),
            })
        });
    }

    /// Saves, closes and starts again.
    pub fn restart(&mut self) {
        self.services.restart.store(true, Ordering::SeqCst);
        self.start_exit();
    }

    pub fn skip_update(&mut self) {
        let UpdateState::Available { version, .. } = &self.services.update else {
            return;
        };
        self.editing.general.skipped_version = Some(version.clone());
        self.services.update = UpdateState::Idle;
        self.notices
            .retain(|n| n.action != Some(NoticeAction::Update));
        self.commit_settings();
    }

    // -------------------------------------------------------------- desktop

    pub fn on_desktop(&mut self, event: DesktopEvent) {
        match event {
            DesktopEvent::Show => self.services.show_wanted = true,
            DesktopEvent::Exit => {
                // Shown, so that saving and any trouble with it are seen.
                self.services.show_wanted = true;
                self.services.exit_wanted = true;
            }
            DesktopEvent::Run(action) => self.run_action(action),
            DesktopEvent::Refused(actions) => self.refused(&actions),
        }
    }

    /// Every frame: keeps the tray and the window in step.
    pub fn tick_services(&mut self, ctx: &egui::Context) {
        let Some(desktop) = &self.services.desktop else {
            return;
        };
        let tray_on = self.settings.general.minimise_to_tray && matches!(self.phase, Phase::Open);
        let open = matches!(self.phase, Phase::Open);
        let running = self.engine.instances().map_or(0, |all| all.len());
        // Counts only, and no uptime, so nothing has to repaint for it.
        let states = self.accounts.iter().map(|account| account.state.kind);
        let mut counts = StatusCounts::of(states, env!("CARGO_PKG_VERSION"));
        counts.clients = Some(running);
        let status = counts.short();
        let title = if open {
            format!("Suigin: {status}")
        } else {
            "Suigin".to_owned()
        };
        if self.services.title != title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.services.title = title;
        }
        let tray = tray_on.then(|| Tray {
            groups: self.services.tray_groups.clone(),
            running,
            status,
        });
        if self.services.tray != tray {
            desktop.tray(tray.clone());
            self.services.tray = tray;
        }
        let minimised = ctx.input(|i| i.viewport().minimized) == Some(true);
        let show = std::mem::take(&mut self.services.show_wanted)
            || (self.services.window == Window::Hidden && !tray_on);
        if show {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.services.window = Window::Restoring;
            ctx.request_repaint();
        } else if !minimised {
            self.services.window = Window::Shown;
        } else if tray_on && self.services.window == Window::Shown {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.services.window = Window::Hidden;
        }
        if std::mem::take(&mut self.services.exit_wanted) {
            // The close button's path, which saves first.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    // -------------------------------------------------------------- the pages

    /// A settings page was opened or left.
    pub fn reset_service_page(&mut self) {
        self.settings_search = Default::default();
        self.services.page.token = None;
        self.services.page.webhook.clear();
        self.services.page.webhook_error = None;
        self.services.page.captcha = Default::default();
        self.services.page.proxies = Default::default();
        self.services.page.privacy = Default::default();
        self.services.page.remote.leave();
        self.schedule.webhook.clear();
        self.schedule.webhook_error = None;
        self.schedule.skipped = None;
        self.schedule.goals.leave();
        self.services.page.cookie_reads = None;
        if self.settings_tab == Tab::LocalApi {
            self.load_cookie_reads();
        }
        if self.settings_tab == Tab::About {
            self.load_pc();
        }
        if self.settings_tab == Tab::Remote {
            self.load_service_state();
            self.load_remote_cookie_reads();
        }
    }

    fn load_cookie_reads(&mut self) {
        self.load_reads("api-audit.log", |app, reads| {
            app.services.page.cookie_reads = Some(reads);
        });
    }

    fn load_remote_cookie_reads(&mut self) {
        self.load_reads("remote-cookie-audit.log", |app, reads| {
            app.services.page.remote.cookie_reads = Some(reads);
        });
    }

    /// Reads the newest entries of a cookie log and hands them to `keep`.
    fn load_reads(&mut self, name: &str, keep: fn(&mut App, Vec<CookieRead>)) {
        let Some(folder) = &self.services.data_folder else {
            keep(self, Vec::new());
            return;
        };
        let log = folder.join("logs").join(name);
        self.background.read(async move {
            let read = tokio::task::spawn_blocking(move || api::cookie_reads(&log, 20)).await;
            apply(move |app| match read {
                Ok(Ok(reads)) => keep(app, reads),
                Ok(Err(error)) => {
                    keep(app, Vec::new());
                    app.warn(
                        format!("The cookie access log could not be read: {error}."),
                        "Check that you can read Suigin's log folder.",
                    );
                }
                Err(_) => {}
            })
        });
    }

    fn on_api_status(&mut self, status: ApiStatus) {
        self.services.api_status = status;
        // Starting may have made the first token.
        self.services.page.has_token = matches!(self.engine.api_token(), Ok(Some(_)));
    }

    pub fn retry_api(&mut self) {
        if let Some(api) = &mut self.services.api {
            api.retry();
        }
    }

    pub fn show_token(&mut self, show: bool) {
        self.services.page.token = if show {
            self.engine.api_token().ok().flatten()
        } else {
            None
        };
    }

    pub fn copy_token(&mut self) {
        let (Ok(Some(token)), Some(copy)) = (self.engine.api_token(), self.services.copy.clone())
        else {
            return;
        };
        self.background.read(async move {
            let copied = tokio::task::spawn_blocking(move || copy(token)).await;
            apply(move |app| {
                if matches!(copied, Ok(true)) {
                    app.info("The token is on the clipboard, outside its history.");
                } else {
                    app.warn(
                        "The token could not be copied.",
                        "Close programs that hold the clipboard and try again.",
                    );
                }
            })
        });
    }

    pub fn new_token(&mut self) {
        let shown = self.services.page.token.is_some();
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let made = engine.renew_api_token().await;
            apply(move |app| {
                if let Some(token) = app.saved(made) {
                    app.services.page.token = shown.then_some(token);
                    app.services.page.has_token = true;
                    app.info("A new token was made. The old one no longer works.");
                }
                app.refetch();
            })
        });
    }

    /// Saves the typed address and turns Discord messages on.
    pub fn save_webhook(&mut self) {
        let typed = self.services.page.webhook.0.trim();
        if typed.is_empty() {
            return;
        }
        let url = SecretString::from(typed);
        self.services.page.webhook_error = None;
        let mut settings = self.settings.clone();
        settings.notifications.discord = true;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = match engine.set_discord_webhook(Some(url)).await {
                Ok(()) => engine.set_settings(settings).await,
                Err(error) => Err(error),
            };
            apply(move |app| {
                match done {
                    Err(error @ ram_engine::EngineError::Api(_)) => {
                        app.services.page.webhook_error = Some(error.explain());
                    }
                    done => {
                        if app.saved(done).is_some() {
                            app.services.page.webhook.clear();
                            app.editing.notifications.discord = true;
                        }
                    }
                }
                app.refetch();
            })
        });
    }

    pub fn remove_webhook(&mut self) {
        self.editing.notifications.discord = false;
        self.commit_settings();
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.set_discord_webhook(None).await });
    }

    pub fn test_toast(&mut self) {
        if let Some(desktop) = &self.services.desktop {
            desktop.notify("Suigin", TEST_TEXT);
        }
    }

    /// Posts to the typed address. The engine does not hand out the saved one.
    pub fn test_webhook(&mut self) {
        let url = SecretString::from(self.services.page.webhook.0.trim());
        let Some(notifier) = self.services.notifier.clone() else {
            return;
        };
        self.services.page.webhook_error = None;
        self.background.read(async move {
            let sent = notifier.webhook(&url, TEST_TEXT).await;
            apply(move |app| {
                if sent {
                    app.info("The test message was sent to Discord.");
                } else {
                    app.services.page.webhook_error = Some(explanation(
                        "The test message could not be sent.",
                        "Check the address and your internet connection.",
                    ));
                }
            })
        });
    }

    pub(crate) fn choose_helper(&mut self) {
        let Some(pick) = self.services.pick_helper.clone() else {
            return;
        };
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            apply(move |app| {
                if let Ok(Some(path)) = picked {
                    app.editing.launch.multi_instance_helper = Some(path);
                    app.commit_settings();
                }
            })
        });
    }

    pub(crate) fn choose_client(&mut self) {
        let Some(pick) = self.services.pick_client.clone() else {
            return;
        };
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || {
                let path = pick()?;
                let usable = ram_launch::usable_client(&path);
                Some((path, usable))
            });
            let picked = picked.await;
            apply(move |app| match picked {
                Ok(Some((path, true))) => {
                    app.editing.launch.client_path = Some(path);
                    app.commit_settings();
                }
                Ok(Some((_, false))) => app.warn(
                    "That file cannot be used as the Roblox client.",
                    "Choose a RobloxPlayerBeta.exe on this PC.",
                ),
                _ => {}
            })
        });
    }

    pub(crate) fn start_helper(&mut self) {
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let started = engine.start_helper().await;
            crate::background::update(move |app| match started {
                Ok(()) => app.info("The helper program is running."),
                Err(error) => app.report(&error),
            })
        });
    }

    pub fn choose_client_settings(&mut self) {
        let Some(pick) = self.services.pick_file.clone() else {
            return;
        };
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            apply(move |app| {
                if let Ok(Some(path)) = picked {
                    app.editing.launch.custom_client_settings = Some(path);
                    app.commit_settings();
                }
            })
        });
    }

    pub fn open_link(&self, address: &'static str) {
        if let Some(desktop) = &self.services.desktop {
            desktop.open(address);
        }
    }
}
