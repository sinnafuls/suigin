//! Desktop application: joins the real parts and opens the window.

#![windows_subsystem = "windows"]

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use ram_api::{Endpoints, RobloxClient};
use ram_app::{Exit, Host};
use ram_core::Explain;
use ram_core::settings::LaunchSettings;
use ram_engine::{ClientParts, Engine, Store};
use ram_launch::{NamedObjectGuard, WindowsLauncher};
use ram_vault::{FileVault, LegacyFiles};
use ram_watch::{
    WindowsHosts, WindowsMemoryScanner, WindowsPower, WindowsProcesses, WindowsTuning,
};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt;

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            tracing::error!(problem, "the app could not start");
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Suigin")
                .set_description(problem)
                .show();
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("Windows did not say where the app is: {error}"))?;
    // What the Windows service runs to stop the app.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--quit")
    {
        ram_app::quit_running();
        return Ok(());
    }
    // A second start shows the window that is already open.
    let Some(instance) = ram_app::claim() else {
        return Ok(());
    };
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("Windows did not say where app data is kept (LOCALAPPDATA is not set).")?;
    let folder = local.join("suigin");
    // Without a log the app still works; the window says so.
    let log_problem = log_to(&folder.join("logs"))
        .err()
        .map(|error| error.to_string());
    // Finishes or undoes an update that was interrupted.
    if let Err(error) = ram_update::recover(&exe) {
        tracing::warn!(%error, "an earlier update could not be tidied up");
    }

    let runtime = tokio::runtime::Runtime::new()
        .map_err(|error| format!("Windows could not start the background threads: {error}"))?;
    let store = Store::new(Arc::new(FileVault::new(folder.clone())));
    let api = RobloxClient::new(Endpoints::default(), store.clone())
        .map_err(|error| error.explain().message)?;
    let parts = ClientParts {
        launcher: Arc::new(WindowsLauncher::new(LaunchSettings::default())),
        guard: Arc::new(NamedObjectGuard::new()),
        processes: Arc::new(WindowsProcesses::new()),
        log_folder: local.join("Roblox").join("logs"),
    };
    let engine = {
        let _inside = runtime.enter();
        Engine::with_clients(store, Arc::new(api), Arc::new(LegacyFiles::new()), parts)
    };
    engine.tune_with(Arc::new(WindowsTuning::new(&folder)));
    engine.stay_awake_with(Arc::new(WindowsPower::new()));
    engine.scripts_with(local, Arc::new(WindowsHosts));
    {
        let _inside = runtime.enter();
        engine.scan_memory_with(Arc::new(WindowsMemoryScanner));
    }
    let host = Host {
        data_folder: folder,
        exe: exe.clone(),
        log_problem,
    };
    let exit = ram_app::run(engine, runtime.handle().clone(), host)
        .map_err(|error| format!("The window could not be opened: {error}"))?;
    if exit == Exit::Restart {
        // Ends the background tasks, which lets go of the account file.
        drop(runtime);
        drop(instance);
        std::process::Command::new(&exe).spawn().map_err(|error| {
            format!("The update is installed, but Suigin could not restart: {error}")
        })?;
    }
    Ok(())
}

/// Logs to `app.log`, keeping the log of the previous run beside it.
fn log_to(folder: &Path) -> std::io::Result<()> {
    fs::create_dir_all(folder)?;
    let current = folder.join("app.log");
    // Fails on the first run, or while another copy is running.
    let _ = fs::rename(&current, folder.join("app.previous.log"));
    let file = File::options().append(true).create(true).open(current)?;
    let levels = Targets::new()
        .with_default(LevelFilter::WARN)
        .with_target("ram_", LevelFilter::DEBUG);
    let lines = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(Mutex::new(file));
    let subscriber = tracing_subscriber::registry()
        .with(levels)
        .with(lines)
        .with(ram_app::Recent);
    if tracing::subscriber::set_global_default(subscriber).is_ok() {
        // The message of a panic could quote a secret, so only its place is kept.
        std::panic::set_hook(Box::new(|panic| {
            let place = panic.location().map(ToString::to_string);
            tracing::error!(place, "internal error");
        }));
    }
    Ok(())
}
