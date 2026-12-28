//! Runs the remote command channel as the settings say, and starts the service
//! program with administrator rights when the user asks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ram_companion::{ChannelError, Server, State};
use ram_core::Explain;
use ram_core::settings::{RemoteSettings, RemoteTransport};
use ram_engine::Engine;
use ram_server::{PowerAction, RemoteHandler, WindowsPower};
use tokio::sync::watch;

/// Where to connect. The number changes with a new token or to try again.
type Wanted = Option<(String, RemoteTransport, u32)>;

/// What the channel tells the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Report {
    State(Option<State>),
    /// Why it could not be started.
    Failed(String),
    Power(PowerAction),
}

/// Dropping it closes the connection.
pub(crate) struct Channel {
    wanted: watch::Sender<Wanted>,
    attempt: u32,
}

impl Channel {
    pub fn new(
        engine: Arc<Engine>,
        runtime: &tokio::runtime::Handle,
        logs: PathBuf,
        report: impl Fn(Report) + Clone + Send + Sync + 'static,
    ) -> Self {
        let (wanted, watched) = watch::channel(None);
        runtime.spawn(serve(engine, logs, watched, report));
        Self { wanted, attempt: 0 }
    }

    /// Starts, moves or stops. Nothing happens if nothing changes.
    pub fn set(&self, settings: &RemoteSettings) {
        let wanted = settings
            .on()
            .then(|| (settings.endpoint.clone(), settings.transport, self.attempt));
        self.wanted
            .send_if_modified(|now| std::mem::replace(now, wanted.clone()) != wanted);
    }

    /// The next `set` connects anew: the token changed, or a retry was asked.
    pub fn renew(&mut self) {
        self.attempt += 1;
    }
}

async fn serve(
    engine: Arc<Engine>,
    logs: PathBuf,
    mut wanted: watch::Receiver<Wanted>,
    report: impl Fn(Report) + Clone + Send + Sync + 'static,
) {
    let told = report.clone();
    let handler = RemoteHandler::new(
        Arc::clone(&engine),
        Arc::new(WindowsPower),
        logs,
        Box::new(move |action| told(Report::Power(action))),
    );
    loop {
        let next = wanted.borrow_and_update().clone();
        let Some((endpoint, transport, _)) = next else {
            report(Report::State(None));
            if wanted.changed().await.is_err() {
                return;
            }
            continue;
        };
        let server = match engine.remote_token() {
            Ok(Some(token)) => Server::new(&endpoint, transport, token, env!("CARGO_PKG_VERSION"))
                .map_err(str::to_owned),
            Ok(None) => Err("Save a token first.".to_owned()),
            Err(error) => Err(error.explain().message),
        };
        let connection = async {
            match &server {
                Ok(server) => {
                    let state = |state| report(Report::State(Some(state)));
                    ram_companion::run(server, &handler, state).await;
                }
                Err(why) => report(Report::Failed(why.clone())),
            }
            // It stays stopped until something is changed.
            std::future::pending::<()>().await;
        };
        tokio::select! {
            changed = wanted.changed() => if changed.is_err() {
                return;
            },
            () = connection => {}
        }
    }
}

/// What the Remote page says about the connection.
pub(crate) fn words(state: State) -> String {
    let why = |error: ChannelError| format!("{error}.");
    match state {
        State::Connecting => "Connecting.".to_owned(),
        State::Connected => "Connected.".to_owned(),
        State::Waiting(error) => format!("Trying again: {}", why(error)),
        State::Stopped(error) => format!("Stopped: {}", why(error)),
    }
}

/// Runs `suigin-service <command>` as administrator, in its own window, where
/// it asks before it changes anything. Installing uses the copy beside the app,
/// everything else the one under Program Files when there is one.
pub(crate) fn run_elevated(app_folder: &Path, command: &str) -> Result<(), String> {
    let installed = (command != "install")
        .then(ram_service::installed_program)
        .flatten();
    let exe = installed.unwrap_or_else(|| app_folder.join(ram_service::PROGRAM));
    if !exe.is_file() {
        return Err(format!("{} is missing.", ram_service::PROGRAM));
    }
    win::elevate(&exe, &format!("{command} --pause"))
}

mod win {
    #![allow(unsafe_code)]

    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    pub(super) fn elevate(exe: &Path, arguments: &str) -> Result<(), String> {
        let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain([0]).collect() };
        let exe = wide(exe.as_os_str());
        let arguments = wide(arguments.as_ref());
        let verb = wide("runas".as_ref());
        // SAFETY: every string ends in NUL; the window and folder may be null.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                exe.as_ptr(),
                arguments.as_ptr(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // Above 32 is success.
        if result as usize > 32 {
            Ok(())
        } else {
            Err("Windows did not start it as administrator.".to_owned())
        }
    }
}
