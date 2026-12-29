//! What each command of the remote channel does. See `docs/remote.md`.
//!
//! Settings are read for every command, so turning something off counts at
//! once. A command id is written to disk before its command runs, so that no
//! restart of the app or the PC runs it twice.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ram_companion::Handler;
use ram_core::remote::{Command, Reply, Seen, Status, usable_id};
use ram_core::settings::{RemoteScope, Settings};
use ram_core::{Account, Explain, SecretString, StateKind};
use ram_engine::{Engine, EngineError};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use zeroize::Zeroizing;

use crate::v1::launch_group;
use crate::view::AccountView;

/// Cookies taken or given by one command.
const MOST_COOKIES: usize = 25;
/// At this size a log becomes `.old`, replacing the one before.
const LARGEST_LOG: u64 = 5 * 1024 * 1024;
/// The notice Windows gives before the PC restarts or shuts down.
pub const POWER_DELAY_SECONDS: u32 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Restart,
    ShutDown,
    Cancel,
}

pub trait Power: Send + Sync {
    fn run(&self, action: PowerAction) -> io::Result<()>;
}

/// The arguments of `shutdown.exe`.
fn arguments(action: PowerAction) -> Vec<String> {
    let delayed = |switch: &str| {
        vec![
            switch.to_owned(),
            "/t".to_owned(),
            POWER_DELAY_SECONDS.to_string(),
            "/f".to_owned(),
            "/c".to_owned(),
            "A remote command to Suigin asked for this. To stop it, cancel it in Suigin or run \
             shutdown /a."
                .to_owned(),
        ]
    };
    match action {
        PowerAction::Restart => delayed("/r"),
        PowerAction::ShutDown => delayed("/s"),
        PowerAction::Cancel => vec!["/a".to_owned()],
    }
}

/// Asked of Windows rather than the environment, which a user can set.
fn system_directory() -> io::Result<PathBuf> {
    let mut wide = [0u16; 260];
    // SAFETY: the buffer holds as many units as are said.
    #[allow(unsafe_code)]
    let length = unsafe { GetSystemDirectoryW(wide.as_mut_ptr(), wide.len() as u32) } as usize;
    if length == 0 || length >= wide.len() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(OsString::from_wide(&wide[..length]).into())
}

/// When the restart or shutdown asked from here happens, while one is pending.
pub type PendingPower = Arc<Mutex<Option<Instant>>>;

/// What the window should hear of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    Power(PowerAction),
    /// Cookies of this many accounts were given to the server.
    Cookies(usize),
}

/// `shutdown.exe` of this Windows.
pub struct WindowsPower;

impl Power for WindowsPower {
    fn run(&self, action: PowerAction) -> io::Result<()> {
        let exe = system_directory()?.join("shutdown.exe");
        let status = std::process::Command::new(exe)
            .args(arguments(action))
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other("shutdown.exe refused"))
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Accounts,
    Settings,
    Status,
    Instances,
    Cookies,
    AddCookies,
    ChangeSettings,
    WriteScript,
    DeleteScript,
    RemoveAccounts,
    RefreshSessions,
    CloseClients,
    RemoveRestricted,
    Switch,
    Power(PowerAction),
}

/// What an action needs beyond the channel being on.
#[derive(Clone, Copy)]
enum Needs {
    Nothing,
    Scope(RemoteScope),
    Power,
}

const ACTIONS: [(&str, Action, Needs); 17] = {
    use Action as A;
    use Needs::{Nothing, Scope};
    use RemoteScope as S;
    [
        ("get_accounts", A::Accounts, Nothing),
        ("get_settings", A::Settings, Nothing),
        ("get_status", A::Status, Nothing),
        ("get_instances", A::Instances, Nothing),
        ("get_cookies", A::Cookies, Scope(S::ReadCookies)),
        ("post_cookies", A::AddCookies, Scope(S::Manage)),
        ("post_settings", A::ChangeSettings, Scope(S::Settings)),
        ("post_scripts", A::WriteScript, Scope(S::Scripts)),
        ("delete_script", A::DeleteScript, Scope(S::Scripts)),
        ("delete_cookie", A::RemoveAccounts, Scope(S::Manage)),
        ("refresh_sessions", A::RefreshSessions, Scope(S::Manage)),
        ("quit_roblox", A::CloseClients, Scope(S::Manage)),
        (
            "clear_restricted_cookies",
            A::RemoveRestricted,
            Scope(S::Manage),
        ),
        ("switch_account", A::Switch, Scope(S::Manage)),
        ("restart_pc", A::Power(PowerAction::Restart), Needs::Power),
        ("shutdown_pc", A::Power(PowerAction::ShutDown), Needs::Power),
        // Stopping the one asked from here is always allowed.
        ("cancel_power", A::Power(PowerAction::Cancel), Nothing),
    ]
};

/// The settings a command may change. Nothing that has a notice, starts a
/// program, sends data anywhere or removes anything belongs here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    launch_delay_seconds: Option<u64>,
    shuffle_server: Option<bool>,
    hide_usernames: Option<bool>,
    toast: Option<bool>,
    notify_on_disconnect: Option<bool>,
    notify_on_session_expired: Option<bool>,
}

impl Patch {
    fn apply(self, settings: &mut Settings) {
        fn set<T>(to: &mut T, from: Option<T>) {
            if let Some(from) = from {
                *to = from;
            }
        }
        let delay = self.launch_delay_seconds;
        // No shorter than the settings page allows.
        let delay = delay.map(|s| Duration::from_secs(s.clamp(1, 3600)));
        set(&mut settings.launch.delay, delay);
        set(&mut settings.launch.shuffle_server, self.shuffle_server);
        set(&mut settings.general.hide_usernames, self.hide_usernames);
        set(&mut settings.notifications.toast, self.toast);
        set(
            &mut settings.notifications.on_disconnect,
            self.notify_on_disconnect,
        );
        set(
            &mut settings.notifications.on_session_expired,
            self.notify_on_session_expired,
        );
    }
}

/// What of the settings may be told: what `post_settings` can change and a
/// count or two. A field is added here by name or it is not sent, so that no
/// path, address or user name ever is.
fn told_settings(settings: &Settings) -> Value {
    json!({
        "launch_delay_seconds": settings.launch.delay.as_secs(),
        "shuffle_server": settings.launch.shuffle_server,
        "hide_usernames": settings.general.hide_usernames,
        "toast": settings.notifications.toast,
        "notify_on_disconnect": settings.notifications.on_disconnect,
        "notify_on_session_expired": settings.notifications.on_session_expired,
        "multi_instance": settings.launch.multi_instance,
        "script_hosts": settings.scripts.hosts.len(),
    })
}

#[derive(Debug)]
struct Failure(String);

impl From<&str> for Failure {
    fn from(why: &str) -> Self {
        Self(why.to_owned())
    }
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        Self(error.explain().message)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cookies {
    cookies: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    name: String,
    content: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    group: Option<String>,
    launch: Option<String>,
}

fn payload<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Failure> {
    // The serde message is left out: it can quote what was sent.
    serde_json::from_value(value).map_err(|_| "The payload is not right for this action.".into())
}

/// Done, and what it was told to report.
pub type Told = Box<dyn Fn(Heard) + Send + Sync>;

pub struct RemoteHandler {
    engine: Arc<Engine>,
    power: Arc<dyn Power>,
    pending: PendingPower,
    /// Where `remote-seen.json` and the two logs are.
    folder: PathBuf,
    seen: Mutex<Option<Seen>>,
    told: Told,
}

/// One line of JSON, at the end of a log that is kept to two files.
fn record(path: &Path, line: &Value) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    if fs::metadata(path).is_ok_and(|found| found.len() >= LARGEST_LOG) {
        fs::rename(path, path.with_extension("old"))?;
    }
    let mut file = fs::File::options().append(true).create(true).open(path)?;
    let mut line = line.to_string();
    line.push('\n');
    file.write_all(line.as_bytes())
}

fn now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}

impl RemoteHandler {
    /// `folder` is where the logs go. `told` hears of power commands and of
    /// cookies given. Whoever else cancels a shutdown clears `pending`.
    pub fn new(
        engine: Arc<Engine>,
        power: Arc<dyn Power>,
        pending: PendingPower,
        folder: PathBuf,
        told: Told,
    ) -> Self {
        Self {
            engine,
            power,
            pending,
            folder,
            seen: Mutex::new(None),
            told,
        }
    }

    /// Remembers `id` on disk. `Ok(false)` when it is there already.
    fn first_time(&self, id: &str) -> io::Result<bool> {
        let file = self.folder.join("remote-seen.json");
        let mut held = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let mut seen = match held.clone() {
            Some(seen) => seen,
            None => match fs::read(&file) {
                // A file that cannot be understood stops every command rather
                // than letting an old one run again.
                Ok(bytes) => serde_json::from_slice(&bytes)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Seen::default(),
                Err(error) => return Err(error),
            },
        };
        if !seen.first_time(id) {
            return Ok(false);
        }
        fs::create_dir_all(&self.folder)?;
        let aside = file.with_extension("tmp");
        let mut out = fs::File::create(&aside)?;
        out.write_all(&serde_json::to_vec(&seen)?)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&aside, &file)?;
        *held = Some(seen);
        Ok(true)
    }

    fn chosen(&self, user_ids: &[u64]) -> Result<Vec<Account>, Failure> {
        if user_ids.is_empty() {
            return Err("Name the accounts in user_ids.".into());
        }
        let accounts = self.engine.accounts()?;
        let chosen: Vec<Account> = accounts
            .into_iter()
            .filter(|a| user_ids.contains(&a.user_id.0))
            .collect();
        if chosen.is_empty() {
            return Err("No such account.".into());
        }
        Ok(chosen)
    }

    async fn run(&self, action: Action, command: Command) -> Result<Value, Failure> {
        let engine = &self.engine;
        Ok(match action {
            Action::Accounts => {
                let accounts = engine.accounts()?;
                let views = accounts.iter().map(|a| {
                    let mut view = AccountView::from(a);
                    // People keep passwords in these.
                    view.description.clear();
                    view.fields.clear();
                    let mut view = serde_json::to_value(view)?;
                    view["state"] = serde_json::to_value(a.state.kind)?;
                    Ok(view)
                });
                let views: Result<Vec<Value>, serde_json::Error> = views.collect();
                Value::from(views.map_err(|_| "The accounts could not be written.")?)
            }
            Action::Settings => told_settings(&engine.settings()?),
            Action::Status => serde_json::to_value(engine.status()?)
                .map_err(|_| "The status could not be written.")?,
            Action::Instances => serde_json::to_value(engine.instances()?)
                .map_err(|_| "The clients could not be written.")?,
            Action::Cookies => self.cookies(&command)?,
            Action::AddCookies => {
                let Cookies { cookies } = payload(command.payload)?;
                if cookies.is_empty() || cookies.len() > MOST_COOKIES {
                    return Err("Send 1 to 25 cookies.".into());
                }
                let total = cookies.len();
                let mut added = 0;
                for cookie in cookies.into_iter().map(SecretString::new) {
                    added += usize::from(engine.add_by_cookie(cookie).await.is_ok());
                }
                if added < total {
                    return Err(Failure(format!("{added} of {total} cookies were taken.")));
                }
                json!({ "added_or_renewed": added })
            }
            Action::ChangeSettings => {
                let patch: Patch = payload(command.payload)?;
                engine
                    .change_settings(|settings| patch.apply(settings))
                    .await?;
                Value::Null
            }
            Action::WriteScript | Action::DeleteScript => {
                let Script { name, content } = payload(command.payload)?;
                let write = matches!(action, Action::WriteScript);
                if write != content.is_some() {
                    return Err("The payload is not right for this action.".into());
                }
                let change = engine.remote_script(name, content).await?;
                if let Some(why) = change.why {
                    let all = change.done + change.failed;
                    let done = change.done;
                    return Err(Failure(format!("Done in {done} of {all} folders. {why}")));
                }
                json!({ "folders": change.done })
            }
            Action::RemoveAccounts => {
                let ids: Vec<_> = self
                    .chosen(&command.user_ids)?
                    .iter()
                    .filter(|a| !a.protected)
                    .map(|a| a.id)
                    .collect();
                json!({ "removed": engine.remove_after_backup(&ids).await? })
            }
            Action::RemoveRestricted => {
                let ids: Vec<_> = engine
                    .accounts()?
                    .iter()
                    .filter(|a| a.state.kind == StateKind::Moderated && !a.protected)
                    .map(|a| a.id)
                    .collect();
                json!({ "removed": engine.remove_after_backup(&ids).await? })
            }
            Action::RefreshSessions => {
                let ids: Vec<_> = if command.user_ids.is_empty() {
                    engine.accounts()?.iter().map(|a| a.id).collect()
                } else {
                    self.chosen(&command.user_ids)?
                        .iter()
                        .map(|a| a.id)
                        .collect()
                };
                engine.check_health(&ids).await?;
                json!({ "checked": ids.len() })
            }
            Action::CloseClients => {
                // Nobody is here to ask about the protected ones.
                let accounts = engine.accounts()?;
                for account in accounts.iter().filter(|a| !a.protected) {
                    engine.cancel_launch(account.id)?;
                }
                let open = |id| !accounts.iter().any(|a| a.protected && Some(a.id) == id);
                let mut clients = engine.instances()?;
                clients.retain(|c| open(c.account));
                let mut failed = None;
                // One that stays open does not stop the others.
                for client in &clients {
                    if let Err(error) = engine.close_client(client.process).await {
                        failed = Some(error);
                    }
                }
                if let Some(error) = failed {
                    return Err(error.into());
                }
                json!({ "closed": clients.len() })
            }
            Action::Switch => match payload(command.payload)? {
                Switch {
                    group: Some(group),
                    launch: None,
                } => {
                    engine.switch_now(&group).await?;
                    Value::Null
                }
                Switch {
                    group: None,
                    launch: Some(name),
                } => json!({ "queued": launch_group(engine, &name)? }),
                _ => return Err("Give `group` or `launch`.".into()),
            },
            Action::Power(action) => {
                self.power
                    .run(action)
                    .map_err(|_| "Windows did not take the power command.")?;
                let delay = Duration::from_secs(POWER_DELAY_SECONDS.into());
                *self.pending() = (action != PowerAction::Cancel).then(|| Instant::now() + delay);
                (self.told)(Heard::Power(action));
                json!({ "delay_seconds": POWER_DELAY_SECONDS })
            }
        })
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Each account is recorded before its cookie is given; no record, no
    /// cookie.
    fn cookies(&self, command: &Command) -> Result<Value, Failure> {
        let chosen = self.chosen(&command.user_ids)?;
        if chosen.len() > MOST_COOKIES {
            return Err("Ask for at most 25 accounts at once.".into());
        }
        let log = self.folder.join("remote-cookie-audit.log");
        let mut given = Vec::new();
        for account in chosen {
            let line = json!({
                "time": now(),
                "command_id": command.command_id,
                "account": account.id,
                "outcome": "requested",
            });
            record(&log, &line).map_err(|_| "The cookie log cannot be written.")?;
            let cookie: Zeroizing<String> =
                Zeroizing::new(self.engine.reveal_cookie(account.id)?.expose().clone());
            given.push(json!({ "user_id": account.user_id.0, "cookie": *cookie }));
        }
        (self.told)(Heard::Cookies(given.len()));
        Ok(Value::from(given))
    }

    async fn judge(&self, command: Command) -> (&'static str, Status, Value) {
        let failed = |name, why: &str| (name, Status::Failed, Value::from(why));
        let found = ACTIONS.iter().find(|(name, ..)| *name == command.action);
        let name = found.map_or("unknown", |(name, ..)| name);
        if !usable_id(&command.command_id) {
            return failed(name, "The command id is not usable.");
        }
        let settings = match self.engine.settings() {
            Ok(settings) => settings.remote,
            Err(error) => return failed(name, &error.explain().message),
        };
        if !settings.on() {
            return failed(name, "The remote channel is off.");
        }
        match self.first_time(&command.command_id) {
            Ok(true) => {}
            Ok(false) => return (name, Status::Ignored, "Already received.".into()),
            Err(_) => return failed(name, "The command could not be recorded."),
        }
        let Some(&(_, action, needs)) = found else {
            return (name, Status::Ignored, "Unknown action.".into());
        };
        let allowed = match needs {
            Needs::Nothing => true,
            Needs::Scope(scope) => settings.allows(scope),
            Needs::Power => settings.allow_power,
        };
        if !allowed {
            return failed(name, "This PC does not allow that action.");
        }
        // `shutdown /a` would also stop a shutdown that is none of our business.
        if matches!(action, Action::Power(PowerAction::Cancel))
            && self.pending().is_none_or(|at| at <= Instant::now())
        {
            let why = "No restart or shutdown asked from here is pending.";
            return (name, Status::Ignored, why.into());
        }
        match self.run(action, command).await {
            Ok(detail) => (name, Status::Ok, detail),
            Err(Failure(why)) => failed(name, &why),
        }
    }
}

#[async_trait]
impl Handler for RemoteHandler {
    async fn handle(&self, command: Command) -> Reply {
        let command_id = command.command_id.clone();
        let (action, status, detail) = self.judge(command).await;
        let line = json!({
            "time": now(),
            "command_id": usable_id(&command_id).then_some(&command_id),
            "action": action,
            "outcome": status,
        });
        if let Err(error) = record(&self.folder.join("remote-audit.log"), &line) {
            tracing::warn!(%error, "a remote command could not be recorded");
        }
        Reply {
            command_id,
            status,
            detail,
        }
    }
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
