//! Everything that calls Windows: the commands of `suigin-service.exe`.

#![allow(unsafe_code)]

mod pipe;
mod registry;
mod security;
mod service;
mod session;

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use ram_core::remote::Status;
use zeroize::Zeroizing;

use crate::config::{self, Config};
use crate::protocol::{Action, Request, TOKEN_BYTES, hex};
use crate::{PROGRAM, uac};

pub use service::{ServiceState, service_state};

/// The folders of an installed service.
pub(crate) struct Folders {
    /// Under Program Files: the program, its settings and its token.
    pub program: PathBuf,
    /// Under `ProgramData`: the log.
    pub data: PathBuf,
}

impl Folders {
    /// Asked of Windows rather than the environment, which a user can set.
    pub fn find() -> Result<Self, String> {
        Ok(Self {
            program: security::program_files()?.join("Suigin Service"),
            data: security::program_data()?.join("suigin"),
        })
    }

    pub fn exe(&self) -> PathBuf {
        self.program.join(PROGRAM)
    }
    pub fn config(&self) -> PathBuf {
        self.program.join("config.json")
    }
    pub fn token(&self) -> PathBuf {
        self.program.join("token.bin")
    }
    pub fn uac_record(&self) -> PathBuf {
        self.program.join("uac-before.json")
    }
    pub fn log(&self) -> PathBuf {
        self.data.join("service.log")
    }
}

/// The copy under Program Files, when the service is installed. Administrator
/// commands run this one: only administrators can replace it.
pub fn installed_program() -> Option<PathBuf> {
    let exe = Folders::find().ok()?.exe();
    exe.is_file().then_some(exe)
}

const USAGE: &str = "usage: suigin-service <install | uninstall | start | stop | status | \
                     start-app | stop-app | uac-never-notify | uac-restore | run>";

/// Runs one command of the program.
pub fn run_command(command: &str) -> Result<(), String> {
    match command {
        "install" => install(),
        "uninstall" => uninstall(),
        "start" => service::start(),
        "stop" => service::stop(),
        "status" => status(),
        "start-app" => ask(Action::StartApp),
        "stop-app" => ask(Action::StopApp),
        "uac-never-notify" => never_notify(),
        "uac-restore" => restore_uac(),
        "run" => service::run(),
        _ => Err(USAGE.to_owned()),
    }
}

/// Anything but the word `yes` stops.
fn confirm(warning: &str) -> Result<(), String> {
    println!("{warning}");
    println!("Type yes to go on:");
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|error| format!("Nothing could be read: {error}"))?;
    if line.trim() == "yes" {
        Ok(())
    } else {
        Err("Nothing was changed.".to_owned())
    }
}

fn install() -> Result<(), String> {
    // Fails without administrator rights, before anything is written.
    let manager = service::manager(true)?;
    let here = std::env::current_exe().map_err(|error| error.to_string())?;
    let folder = here.parent().ok_or("This program has no folder.")?;
    let app = config::app_in(folder)?;
    let owner = security::current_user()?;
    let folders = Folders::find()?;
    if service_state() != ServiceState::NotInstalled {
        return Err("The service is installed already. Uninstall it first.".to_owned());
    }
    confirm(&format!(
        "This installs SuiginService. It runs as LocalSystem, starts with Windows and can \
         start and stop {app} for the Windows user {name} ({owner}).\n\
         If another account asked for administrator rights, this is that account, not yours: \
         stop here.",
        app = app.display(),
        name = security::account_name(),
    ))?;
    security::private_folder(&folders.program)?;
    security::private_folder(&folders.data)?;
    fs::copy(&here, folders.exe()).map_err(|error| format!("Could not copy: {error}"))?;
    let kept = serde_json::to_vec(&Config { app, owner }).map_err(|error| error.to_string())?;
    fs::write(folders.config(), kept).map_err(|error| format!("Could not write: {error}"))?;
    let mut token = Zeroizing::new([0; TOKEN_BYTES]);
    security::random(token.as_mut())?;
    security::private_file(&folders.token())?
        .write_all(token.as_ref())
        .map_err(|error| format!("The token could not be written: {error}"))?;
    service::create(&manager, &folders.exe())?;
    service::start()?;
    println!("Installed and started. To remove it: suigin-service uninstall");
    Ok(())
}

fn uninstall() -> Result<(), String> {
    let manager = service::manager(true)?;
    let folders = Folders::find()?;
    confirm("This stops and removes SuiginService and puts back any UAC values it changed.")?;
    // First, and a failure stops here: the record of the old values must stay.
    let restored = uac::restore(&registry::Policies, &folders.uac_record())
        .map_err(|error| format!("The UAC values could not be put back: {error}"))?;
    if restored > 0 {
        println!("UAC values put back: {restored}. Restart Windows to apply them.");
    }
    service::delete(&manager)?;
    for file in [
        folders.token(),
        folders.config(),
        folders.exe(),
        folders.log(),
        folders.log().with_extension("old"),
    ] {
        security::remove(&file)?;
    }
    // Only when empty: nothing else is ever deleted.
    security::remove_folder(&folders.program);
    security::remove_folder(&folders.data);
    println!("Removed.");
    Ok(())
}

fn never_notify() -> Result<(), String> {
    service::manager(true)?;
    let folders = Folders::find()?;
    if !folders.config().is_file() {
        return Err("Install the service first: uninstalling it is what puts UAC back.".to_owned());
    }
    confirm(
        "DANGER. This sets the Windows UAC prompt to never notify for the whole PC.\n\
         Any program an administrator runs, including malware, can then take full control \
         of this PC without asking. Do this only on a machine you can afford to lose.\n\
         Undo with: suigin-service uac-restore",
    )?;
    let changed = uac::never_notify(&registry::Policies, &folders.uac_record())
        .map_err(|error| format!("The UAC values could not be changed: {error}"))?;
    println!("Values changed: {changed}. Restart Windows to apply them.");
    Ok(())
}

fn restore_uac() -> Result<(), String> {
    service::manager(true)?;
    let folders = Folders::find()?;
    let restored = uac::restore(&registry::Policies, &folders.uac_record())
        .map_err(|error| format!("The UAC values could not be put back: {error}"))?;
    println!("Values put back: {restored}. Restart Windows to apply them.");
    Ok(())
}

fn send(action: Action) -> Result<String, String> {
    let folders = Folders::find()?;
    let token = Zeroizing::new(fs::read(folders.token()).map_err(
        |_| "The token cannot be read. Run this as administrator, with the service installed.",
    )?);
    let request = Request {
        // Moved, not copied; `Request` wipes it.
        token: std::mem::take(&mut *hex(&token)),
        command_id: uuid::Uuid::new_v4().to_string(),
        action,
    };
    let answer = pipe::ask(pipe::NAME, &request, Some(service::process_id()?))?;
    match answer.status {
        Status::Failed => Err(answer.detail),
        Status::Ok | Status::Ignored => Ok(answer.detail),
    }
}

fn ask(action: Action) -> Result<(), String> {
    println!("{}", send(action)?);
    Ok(())
}

fn status() -> Result<(), String> {
    let state = service_state();
    println!("{}", state.words());
    if state == ServiceState::Running {
        // Only an administrator may ask the service itself.
        match send(Action::Status) {
            Ok(app) => println!("{app}"),
            Err(why) => println!("{why}"),
        }
    }
    Ok(())
}
