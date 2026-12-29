//! Starting the client.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use ram_core::instance::{ProcessKey, ProcessPriority};
use ram_core::privacy::{CleanOutcome, RobloxOpen};
use ram_core::settings::LaunchSettings;
use ram_core::traits::{ClientLauncher, LaunchRequest};
use ram_core::{BrowserTrackerId, LaunchError, SecretString};
use time::OffsetDateTime;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};
use tokio::time::Instant;
use uuid::Uuid;
use windows_sys::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS,
};

use crate::env::{Confined, Environment, Windows};
use crate::fps::{self, AppliedCap};
use crate::{discover, files, privacy, uri, win};

const FPS_RANGE: std::ops::RangeInclusive<u16> = 5..=240;
/// How long a client gets to read the shared settings file.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const READ_POLL: Duration = Duration::from_millis(500);
/// Either shows that a client is past reading its settings.
const READ_MARKERS: [&str; 2] = ["SceneManager: resizing main targets", "Replicator created"];

/// Launches with a cap take the settings file alone. Launches without one share
/// it, so that none of them reads another launch's cap.
enum SettingsLock {
    Shared(#[allow(dead_code)] OwnedRwLockReadGuard<()>),
    Alone(#[allow(dead_code)] OwnedRwLockWriteGuard<()>),
}

/// What a started client keeps until it has read the settings file. Fields drop
/// in order: the value is restored before the lock is released.
struct Pending {
    _cap: Option<AppliedCap>,
    _lock: SettingsLock,
}

/// Starts clients on this PC.
pub struct WindowsLauncher {
    env: Arc<dyn Environment>,
    settings: Mutex<LaunchSettings>,
    cookie_file: Mutex<Option<File>>,
    settings_file: Arc<RwLock<()>>,
    /// Whether a client was started since the last [`settle`](ClientLauncher::settle).
    launched: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl WindowsLauncher {
    /// Also undoes a frame-rate cap that a crash left behind.
    pub fn new(settings: LaunchSettings) -> Self {
        Self::with_env(Arc::new(Windows), settings)
    }

    /// Looks for the client, its settings and its logs only under `root`, which
    /// stands in for `%LOCALAPPDATA%`. An installed Roblox is never found, so
    /// end-to-end tests cannot start it.
    pub fn confined_to(root: PathBuf, settings: LaunchSettings) -> Self {
        Self::with_env(Arc::new(Confined(root)), settings)
    }

    fn with_env(env: Arc<dyn Environment>, settings: LaunchSettings) -> Self {
        let launcher = Self {
            env,
            settings: Mutex::new(settings),
            cookie_file: Mutex::new(None),
            settings_file: Arc::default(),
            launched: AtomicBool::new(false),
        };
        launcher.recover_cap();
        launcher.update_cookie_hold();
        launcher
    }

    pub fn set_settings(&self, settings: LaunchSettings) {
        *lock(&self.settings) = settings;
        self.update_cookie_hold();
    }

    fn recover_cap(&self) {
        let Some(base) = self.env.local_app_data() else {
            return;
        };
        if let Err(error) = fps::recover(&fps::Paths::under(&base)) {
            tracing::warn!(%error, "an earlier frame-rate cap was not restored");
        }
    }

    /// A missing or busy file is not a reason to refuse a launch.
    fn update_cookie_hold(&self) {
        let wanted = lock(&self.settings).hold_client_cookie_file;
        let mut held = lock(&self.cookie_file);
        if !wanted {
            *held = None;
        } else if held.is_none()
            && let Some(base) = self.env.local_app_data()
        {
            *held = files::hold_open(&base.join(r"Roblox\LocalStorage\RobloxCookies.dat"))
                .inspect_err(|error| tracing::warn!(%error, "the client cookie file is not held"))
                .ok();
        }
    }

    /// The program and the command line to start. No await happens between
    /// here and the start, so a cancelled launch never leaves a client behind.
    fn command(
        &self,
        settings: &LaunchSettings,
        uri: &SecretString,
    ) -> Result<(Command, Option<PathBuf>), LaunchError> {
        // A handler picks its own client, so a chosen one would not be started.
        let chosen = settings.client_path.as_deref();
        let chosen =
            chosen.filter(|_| settings.client_path_accepted && !settings.use_protocol_handler);
        let client = discover::client_or(self.env.as_ref(), chosen);
        let (exe, mut command) = if settings.use_protocol_handler {
            let handler =
                discover::handler(self.env.as_ref()).ok_or(LaunchError::ClientNotFound)?;
            let mut command = Command::new(&handler.exe);
            let arguments = if handler.arguments.contains("%1") {
                handler.arguments.replace("%1", uri.expose())
            } else {
                format!("{} {}", handler.arguments, uri.expose())
            };
            command.raw_arg(arguments);
            (handler.exe, command)
        } else {
            let exe = client.clone().ok_or(LaunchError::ClientNotFound)?;
            let mut command = Command::new(&exe);
            command.arg(uri.expose());
            (exe, command)
        };
        if let Some(folder) = exe.parent() {
            command.current_dir(folder);
        }
        Ok((command, client))
    }

    fn start(
        &self,
        settings: &LaunchSettings,
        request: &LaunchRequest,
        cap: Option<u16>,
    ) -> Result<(Option<ProcessKey>, Option<AppliedCap>), LaunchError> {
        let now_ms = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        let uri = uri::launch_uri(
            &request.target,
            &request.ticket,
            request.tracker,
            now_ms,
            Uuid::new_v4(),
        );
        let (mut command, client) = self.command(settings, &uri)?;
        if let Some(source) = &settings.custom_client_settings {
            let folder = client
                .as_deref()
                .and_then(Path::parent)
                .ok_or(LaunchError::ClientNotFound)?;
            files::apply_client_settings(source, folder).map_err(LaunchError::ClientSettings)?;
        }
        let applied = cap
            .map(|cap| {
                let base = self
                    .env
                    .local_app_data()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                AppliedCap::apply(&fps::Paths::under(&base), cap)
            })
            .transpose()
            .map_err(LaunchError::ClientSettings)?;
        let child = command
            .creation_flags(priority_class(request.priority))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(LaunchError::Spawn)?;
        // A bootstrapper is not the client, so its PID is of no use.
        let process = if settings.use_protocol_handler {
            None
        } else {
            Some(ProcessKey {
                pid: child.id(),
                started: win::started_at(&child).map_err(LaunchError::Spawn)?,
            })
        };
        Ok((process, applied))
    }

    fn log_folder(&self) -> Option<PathBuf> {
        Some(self.env.local_app_data()?.join(r"Roblox\logs"))
    }
}

fn priority_class(priority: ProcessPriority) -> u32 {
    match priority {
        ProcessPriority::Low => IDLE_PRIORITY_CLASS,
        ProcessPriority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
        ProcessPriority::Normal => NORMAL_PRIORITY_CLASS,
        ProcessPriority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
    }
}

fn player_logs(folder: &Path) -> HashSet<OsString> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.file_name()))
        .filter(|name| name.to_string_lossy().contains("_Player_"))
        .collect()
}

fn log_shows_read(text: &str, tracker: BrowserTrackerId) -> bool {
    let id = format!("websiteBTId is {tracker}");
    let ours = text
        .match_indices(&id)
        .any(|(at, _)| !text[at + id.len()..].starts_with(|c: char| c.is_ascii_digit()));
    ours && READ_MARKERS.iter().any(|marker| text.contains(marker))
}

/// Returns when a log that appeared after `before` shows that the client with
/// this tracker has started up, or after [`READ_TIMEOUT`].
async fn settings_read(folder: PathBuf, before: HashSet<OsString>, tracker: BrowserTrackerId) {
    let deadline = Instant::now() + READ_TIMEOUT;
    while Instant::now() < deadline {
        tokio::time::sleep(READ_POLL).await;
        // shortcut: reads each new log whole on every poll; upgrade when a
        // client's first minute of log passes a few megabytes.
        let read = player_logs(&folder).difference(&before).any(|name| {
            std::fs::read(folder.join(name))
                .is_ok_and(|bytes| log_shows_read(&String::from_utf8_lossy(&bytes), tracker))
        });
        if read {
            return;
        }
    }
}

#[async_trait]
impl ClientLauncher for WindowsLauncher {
    fn configure(&self, settings: &LaunchSettings) {
        self.set_settings(settings.clone());
    }

    fn settle(&self, clients_running: bool) {
        // Not while a launch is under way.
        let Ok(_alone) = self.settings_file.try_write() else {
            return;
        };
        // A launch that ended after the clients were looked for may have
        // started one that was not seen.
        let launched = self.launched.swap(false, Ordering::SeqCst);
        let Some(base) = self.env.local_app_data() else {
            return;
        };
        let paths = fps::Paths::under(&base);
        let done = if clients_running || launched {
            fps::recover(&paths)
        } else {
            fps::finish(&paths)
        };
        if let Err(error) = done {
            tracing::warn!(%error, "an earlier frame-rate cap was not restored");
        }
    }

    fn clean_traces(&self, install_ids: bool, open: &dyn Fn() -> RobloxOpen) -> CleanOutcome {
        // Held to the end, so that no client starts in the middle.
        let Ok(_alone) = self.settings_file.try_write() else {
            return CleanOutcome::Busy;
        };
        match open() {
            RobloxOpen::Client => return CleanOutcome::ClientOpen,
            RobloxOpen::Tray => return CleanOutcome::TrayOpen,
            RobloxOpen::Nothing => {}
        }
        let Some(base) = self.env.local_app_data() else {
            return CleanOutcome::Busy;
        };
        *lock(&self.cookie_file) = None;
        let report = privacy::clean(&base.join(r"Roblox\LocalStorage"), install_ids);
        self.update_cookie_hold();
        CleanOutcome::Done(report)
    }

    /// Returns once the program has started. The frame-rate cap is restored in
    /// the background, and later launches wait for that where they must.
    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        let settings = lock(&self.settings).clone();
        let cap = request.fps_cap.or(settings.fps_cap);
        if cap.is_some_and(|cap| !FPS_RANGE.contains(&cap)) {
            return Err(LaunchError::Unsupported(
                "the FPS cap must be between 5 and 240",
            ));
        }
        let file = Arc::clone(&self.settings_file);
        let settings_lock = if cap.is_some() {
            SettingsLock::Alone(file.write_owned().await)
        } else {
            SettingsLock::Shared(file.read_owned().await)
        };

        self.recover_cap();
        self.update_cookie_hold();
        let logs = self.log_folder();
        let before = logs.as_deref().map(player_logs).unwrap_or_default();
        let (process, applied) = self.start(&settings, &request, cap)?;
        self.launched.store(true, Ordering::SeqCst);

        let pending = Pending {
            _cap: applied,
            _lock: settings_lock,
        };
        if let Some(logs) = logs {
            let tracker = request.tracker;
            tokio::spawn(async move {
                settings_read(logs, before, tracker).await;
                drop(pending);
            });
        }
        Ok(process)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::Hive;
    use crate::fps::tests::XML;
    use crate::testing::{FakeEnv, StopStub, received_arguments};
    use crate::win::test_support::inspect;
    use ram_core::{AccountId, Explain, JoinTarget, PlaceId};

    fn request(fps_cap: Option<u16>) -> LaunchRequest {
        LaunchRequest {
            account: AccountId::random(),
            target: JoinTarget::Place { place: PlaceId(7) },
            ticket: "FAKE-TICKET".into(),
            tracker: BrowserTrackerId(42),
            fps_cap,
            priority: ProcessPriority::Normal,
        }
    }

    fn launcher(env: &FakeEnv, settings: LaunchSettings) -> WindowsLauncher {
        WindowsLauncher::with_env(Arc::new(env.clone()), settings)
    }

    /// The URI with the parts that differ from run to run blanked.
    fn stable(uri: &str) -> String {
        let (start, rest) = uri.split_once("+launchtime:").unwrap();
        let (time, rest) = rest.split_once('+').unwrap();
        assert!(time.parse::<u64>().unwrap() > 1_700_000_000_000);
        let (middle, rest) = rest.split_once("joinAttemptId%3D").unwrap();
        let (attempt, end) = rest.split_at(36);
        assert!(Uuid::parse_str(attempt).is_ok());
        format!("{start}+launchtime:T+{middle}joinAttemptId%3DA{end}")
    }

    fn expected_uri() -> String {
        let uri = uri::launch_uri(
            &request(None).target,
            &"FAKE-TICKET".into(),
            BrowserTrackerId(42),
            1_700_000_000_001,
            Uuid::nil(),
        );
        stable(uri.expose())
    }

    #[tokio::test]
    async fn the_client_gets_exactly_the_uri() {
        let env = FakeEnv::new();
        let exe = env.install("Roblox", "version-a", 100);
        env.hang(&exe);
        let _stop = StopStub(exe.clone());
        let launcher = launcher(&env, LaunchSettings::default());
        let mut request = request(None);
        request.priority = ProcessPriority::BelowNormal;
        let process = launcher.launch(request).await.unwrap().unwrap();
        let arguments = received_arguments(&exe);
        assert_eq!(arguments.len(), 1);
        assert_eq!(stable(&arguments[0]), expected_uri());
        assert_eq!(
            inspect(process.pid),
            (process.started, BELOW_NORMAL_PRIORITY_CLASS)
        );
    }

    #[tokio::test]
    async fn the_chosen_client_is_started_once_accepted() {
        let env = FakeEnv::new();
        let chosen = env.stub_at("Own", "RobloxPlayerBeta.exe");
        let mut settings = LaunchSettings {
            client_path: Some(chosen.clone()),
            ..LaunchSettings::default()
        };
        let error = launcher(&env, settings.clone())
            .launch(request(None))
            .await
            .unwrap_err();
        assert!(matches!(error, LaunchError::ClientNotFound), "{error:?}");
        settings.client_path_accepted = true;
        launcher(&env, settings)
            .launch(request(None))
            .await
            .unwrap();
        assert_eq!(stable(&received_arguments(&chosen)[0]), expected_uri());
    }

    #[tokio::test]
    async fn the_protocol_handler_gets_the_uri_and_no_key_is_returned() {
        let env = FakeEnv::new();
        let strap = env.stub_at("My Strap", "Strap.exe");
        env.set_handler(
            Hive::CurrentUser,
            &format!("\"{}\" -player \"%1\"", strap.display()),
        );
        let settings = LaunchSettings {
            use_protocol_handler: true,
            ..LaunchSettings::default()
        };
        let process = launcher(&env, settings)
            .launch(request(None))
            .await
            .unwrap();
        assert_eq!(process, None);
        let arguments = received_arguments(&strap);
        assert_eq!(arguments[0], "-player");
        assert_eq!(stable(&arguments[1]), expected_uri());
    }

    fn assert_clean(error: &LaunchError) {
        let why = error.explain();
        let text = format!("{error} {error:?} {} {}", why.message, why.next_step);
        assert!(!text.contains("FAKE-"), "{text}");
    }

    #[tokio::test]
    async fn failures_are_reported_and_never_name_the_ticket() {
        assert!(!format!("{:?}", request(None)).contains("FAKE-"));
        let env = FakeEnv::new();
        for use_protocol_handler in [false, true] {
            let settings = LaunchSettings {
                use_protocol_handler,
                ..LaunchSettings::default()
            };
            let error = launcher(&env, settings)
                .launch(request(None))
                .await
                .unwrap_err();
            assert!(matches!(error, LaunchError::ClientNotFound), "{error:?}");
            assert_clean(&error);
        }

        let exe = env.install("Roblox", "version-a", 100);
        std::fs::write(&exe, "not a program").unwrap();
        env.write_settings(XML);
        let error = launcher(&env, LaunchSettings::default())
            .launch(request(Some(30)))
            .await
            .unwrap_err();
        assert!(matches!(error, LaunchError::Spawn(_)), "{error:?}");
        assert_clean(&error);
        assert_eq!(env.settings(), XML, "a failed start restores at once");

        for cap in [4, 241] {
            let error = launcher(&env, LaunchSettings::default())
                .launch(request(Some(cap)))
                .await
                .unwrap_err();
            assert!(matches!(error, LaunchError::Unsupported(_)), "{error:?}");
            assert_clean(&error);
        }
    }

    async fn pass(seconds: u64) {
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_cap_is_restored_once_the_client_log_shows_it_started() {
        let env = FakeEnv::new();
        env.install("Roblox", "version-a", 100);
        env.write_settings(XML);
        env.write_log(
            "1_Player_OLD_last.log",
            "websiteBTId is 42\nReplicator created",
        );
        let launcher = launcher(&env, LaunchSettings::default());
        launcher.launch(request(Some(240))).await.unwrap();
        assert_eq!(env.settings(), XML.replace(">-1<", ">240<"));

        env.write_log(
            "2_Player_B_last.log",
            "websiteBTId is 421\nReplicator created",
        );
        env.write_log("3_Player_C_last.log", "websiteBTId is 42\n");
        pass(5).await;
        assert!(env.settings().contains(">240<"));

        env.write_log(
            "3_Player_C_last.log",
            "websiteBTId is 42\nReplicator created",
        );
        pass(1).await;
        assert_eq!(env.settings(), XML);
    }

    #[tokio::test(start_paused = true)]
    async fn launches_that_would_share_a_cap_wait_for_each_other() {
        let env = FakeEnv::new();
        env.install("Roblox", "version-a", 100);
        env.write_settings(XML);
        let launcher = launcher(&env, LaunchSettings::default());
        let start = Instant::now();
        // Two launches without a cap do not wait for each other.
        launcher.launch(request(None)).await.unwrap();
        launcher.launch(request(None)).await.unwrap();
        assert_eq!(start.elapsed(), Duration::ZERO);

        launcher.launch(request(Some(30))).await.unwrap();
        assert!(start.elapsed() >= READ_TIMEOUT);
        launcher.launch(request(Some(60))).await.unwrap();
        assert!(start.elapsed() >= READ_TIMEOUT * 2);
        assert!(env.settings().contains(">60<"));
        launcher.launch(request(None)).await.unwrap();
        assert!(start.elapsed() >= READ_TIMEOUT * 3);
        assert_eq!(env.settings(), XML);
    }

    #[tokio::test]
    async fn a_new_launcher_undoes_a_cap_left_by_a_crash() {
        let env = FakeEnv::new();
        env.write_settings(&XML.replace(">-1<", ">30<"));
        let journal = fps::Paths::under(env.path()).journal;
        std::fs::create_dir_all(journal.parent().unwrap()).unwrap();
        std::fs::write(&journal, "previous=-1\n").unwrap();
        // A journal of an earlier version, which named no cap.
        launcher(&env, LaunchSettings::default());
        assert_eq!(env.settings(), XML);
        assert!(!journal.exists());
    }

    #[tokio::test]
    async fn custom_client_settings_apply_every_time() {
        let env = FakeEnv::new();
        let exe = env.install("Roblox", "version-a", 100);
        let source = env.path().join("custom.json");
        let target = exe
            .with_file_name("ClientSettings")
            .join("ClientAppSettings.json");
        let settings = LaunchSettings {
            custom_client_settings: Some(source.clone()),
            ..LaunchSettings::default()
        };
        let launcher = launcher(&env, settings);
        for content in [r#"{"a":1}"#, r#"{"a":2}"#] {
            std::fs::write(&source, content).unwrap();
            launcher.launch(request(None)).await.unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), content);
        }
        std::fs::write(&source, "[]").unwrap();
        let error = launcher.launch(request(None)).await.unwrap_err();
        assert!(matches!(error, LaunchError::ClientSettings(_)));
        assert_clean(&error);
    }

    #[tokio::test]
    async fn the_cookie_file_is_held_only_when_asked() {
        let env = FakeEnv::new();
        env.install("Roblox", "version-a", 100);
        let cookies = env.path().join(r"Roblox\LocalStorage\RobloxCookies.dat");
        let settings = |hold_client_cookie_file| LaunchSettings {
            hold_client_cookie_file,
            ..LaunchSettings::default()
        };
        // Missing: the launch goes ahead, and the next one picks the file up.
        let launcher = launcher(&env, settings(true));
        launcher.launch(request(None)).await.unwrap();
        std::fs::create_dir_all(cookies.parent().unwrap()).unwrap();
        std::fs::write(&cookies, "FAKE").unwrap();
        launcher.launch(request(None)).await.unwrap();
        assert!(std::fs::write(&cookies, "x").is_err());
        launcher.set_settings(settings(false));
        std::fs::write(&cookies, "x").unwrap();
        launcher.set_settings(settings(true));
        assert!(std::fs::write(&cookies, "y").is_err());
        drop(launcher);
        std::fs::write(&cookies, "y").unwrap();
    }
}

#[cfg(test)]
#[path = "clean_tests.rs"]
mod clean_tests;

#[cfg(test)]
#[path = "settle_tests.rs"]
mod settle_tests;
