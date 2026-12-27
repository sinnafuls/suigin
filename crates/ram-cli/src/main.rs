//! Joins the real parts and runs one command.

use std::io::{self, BufRead, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use ram_api::{Endpoints, RobloxClient};
use ram_cli::{Exit, Failure, Host};
use ram_core::settings::LaunchSettings;
use ram_core::{Explain, SecretString};
use ram_engine::{ClientParts, Engine, Store};
use ram_launch::{NamedObjectGuard, WindowsLauncher};
use ram_vault::{FileVault, LegacyFiles};
use ram_watch::WindowsProcesses;

fn main() -> ExitCode {
    // The message of a panic could quote a secret, so only its place is shown.
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        eprintln!("Internal error at {}.", place.unwrap_or_default());
    }));
    // First, while this is the only thread.
    let token = win::take("SUIGIN_API_TOKEN").map(SecretString::new);
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Windows could not start the background threads: {error}");
            return ExitCode::from(Exit::Failed as u8);
        }
    };
    let variable = |name| std::env::var(name).ok();
    let host = Host {
        engine: Box::new(engine),
        token,
        port: variable("SUIGIN_API_PORT"),
        password: Box::new(password),
        interrupt: Box::pin(async {
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        }),
    };
    let arguments = std::env::args_os().collect();
    let (mut out, mut err) = (io::stdout(), io::stderr());
    let code = runtime.block_on(ram_cli::run(arguments, host, &mut out, &mut err));
    ExitCode::from(code)
}

fn engine(clients: bool) -> Result<Arc<Engine>, Failure> {
    let failed = |message: String| {
        Failure::new(
            Exit::Failed,
            "failed",
            message,
            "Check the Windows user profile.",
        )
    };
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| failed("LOCALAPPDATA is not set.".to_owned()))?;
    let store = Store::new(Arc::new(FileVault::new(local.join("suigin"))));
    let api = RobloxClient::new(Endpoints::default(), store.clone())
        .map_err(|error| failed(error.explain().message))?;
    let (api, importer) = (Arc::new(api), Arc::new(LegacyFiles::new()));
    if !clients {
        // Takes no multi-instance lock and watches nothing.
        return Ok(Engine::new(store, api, importer));
    }
    let parts = ClientParts {
        launcher: Arc::new(WindowsLauncher::new(LaunchSettings::default())),
        guard: Arc::new(NamedObjectGuard::new()),
        processes: Arc::new(WindowsProcesses::new()),
        log_folder: local.join("Roblox").join("logs"),
    };
    Ok(Engine::with_clients(store, api, importer, parts))
}

fn password(from_stdin: bool) -> Result<SecretString, Failure> {
    let refused = |message: &str| {
        Failure::new(
            Exit::Refused,
            "password_required",
            message,
            "Type it at the prompt, or pipe it in with --password-stdin.",
        )
    };
    let unreadable = |_| refused("The password could not be read.");
    if from_stdin {
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(unreadable)?;
        let length = line.trim_end_matches(['\r', '\n']).len();
        line.truncate(length);
        return Ok(SecretString::new(line));
    }
    if !io::stdin().is_terminal() {
        return Err(refused("The account file needs a password."));
    }
    let typed = rpassword::prompt_password("Vault password: ").map_err(unreadable)?;
    Ok(SecretString::new(typed))
}

mod win {
    #![allow(unsafe_code)]

    /// Reads a variable and removes it, so that no program started from here,
    /// a Roblox client above all, inherits it.
    pub fn take(name: &str) -> Option<String> {
        let value = std::env::var(name).ok();
        // SAFETY: changing the environment is always safe on Windows, the only
        // platform this is built for.
        unsafe { std::env::remove_var(name) };
        value
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn a_taken_variable_is_gone_for_children() {
            let name = "SUIGIN_TEST_TAKEN_TOKEN";
            // SAFETY: as above.
            unsafe { std::env::set_var(name, "FAKE-TOKEN") };
            assert_eq!(super::take(name).as_deref(), Some("FAKE-TOKEN"));
            assert!(std::env::var_os(name).is_none());
            assert_eq!(super::take(name), None);
        }
    }
}
