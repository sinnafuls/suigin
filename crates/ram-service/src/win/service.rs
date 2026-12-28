//! The Service Control Manager: creating, controlling and being the service.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use windows_sys::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_DOES_NOT_EXIST, NO_ERROR,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, RegisterServiceCtrlHandlerExW, SC_ACTION,
    SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE,
    SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS,
    SERVICE_AUTO_START, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_HANDLE, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
    StartServiceW,
};

use super::security::{check_private, wide};
use super::session::ConsoleApp;
use super::{Folders, pipe};
use crate::config::Config;
use crate::protocol::{Gate, TOKEN_BYTES};
use crate::{SERVICE_NAME, config, log};

/// What Windows says about the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    Stopped,
    Running,
    /// Starting, stopping, or Windows would not say.
    Unknown,
}

impl ServiceState {
    pub fn words(self) -> &'static str {
        match self {
            Self::NotInstalled => "not installed",
            Self::Stopped => "installed, stopped",
            Self::Running => "installed, running",
            Self::Unknown => "state unknown",
        }
    }
}

pub(crate) struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by us and closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn said(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// With `create`, fails for anyone but an administrator.
pub(crate) fn manager(create: bool) -> Result<Handle, String> {
    let access = if create {
        SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE
    } else {
        SC_MANAGER_CONNECT
    };
    // SAFETY: null names mean this PC and its active database.
    let handle = unsafe { OpenSCManagerW(null(), null(), access) };
    if handle.is_null() {
        return Err(said("Run this as administrator"));
    }
    Ok(Handle(handle))
}

fn open(manager: &Handle, access: u32) -> std::io::Result<Handle> {
    let name = wide(SERVICE_NAME);
    // SAFETY: the manager is open and the name ends in NUL.
    let handle = unsafe { OpenServiceW(manager.0, name.as_ptr(), access) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Handle(handle))
}

fn opened(access: u32) -> Result<Handle, String> {
    open(&manager(false)?, access).map_err(|error| format!("The service: {error}"))
}

fn query(service: &Handle) -> Option<SERVICE_STATUS_PROCESS> {
    // SAFETY: an all-zero value is valid for this plain structure.
    let mut status: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
    let mut needed = 0;
    // SAFETY: the buffer is the structure and the size is its size.
    let read = unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            (&raw mut status).cast(),
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        )
    };
    (read != 0).then_some(status)
}

/// Needs no administrator rights.
pub fn service_state() -> ServiceState {
    let Ok(manager) = manager(false) else {
        return ServiceState::Unknown;
    };
    match open(&manager, SERVICE_QUERY_STATUS) {
        Err(error) if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => {
            ServiceState::NotInstalled
        }
        Err(_) => ServiceState::Unknown,
        Ok(service) => match query(&service).map(|status| status.dwCurrentState) {
            Some(SERVICE_RUNNING) => ServiceState::Running,
            Some(SERVICE_STOPPED) => ServiceState::Stopped,
            _ => ServiceState::Unknown,
        },
    }
}

pub(crate) fn process_id() -> Result<u32, String> {
    let status = query(&opened(SERVICE_QUERY_STATUS)?);
    status
        .filter(|s| s.dwCurrentState == SERVICE_RUNNING)
        .map(|s| s.dwProcessId)
        .ok_or_else(|| "The service is not running.".to_owned())
}

pub(crate) fn start() -> Result<(), String> {
    let service = opened(SERVICE_START)?;
    // SAFETY: the service is open and no arguments are passed.
    if unsafe { StartServiceW(service.0, 0, null()) } == 0 {
        return Err(said("The service did not start"));
    }
    Ok(())
}

fn ask_to_stop(service: &Handle) -> bool {
    // SAFETY: an all-zero value is valid for this plain structure.
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: the service is open and `status` is a live local.
    unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) != 0 }
}

/// Asks, and waits up to ten seconds.
fn stop_and_wait(service: &Handle) -> bool {
    let asked = ask_to_stop(service);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if query(service).is_some_and(|s| s.dwCurrentState == SERVICE_STOPPED) {
            return true;
        }
        if !asked || Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(crate) fn stop() -> Result<(), String> {
    let service = opened(SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    if stop_and_wait(&service) {
        Ok(())
    } else {
        Err("The service did not stop.".to_owned())
    }
}

/// Registers the service: LocalSystem, started with Windows, started again
/// after a failure.
pub(crate) fn create(manager: &Handle, exe: &Path) -> Result<(), String> {
    let name = wide(SERVICE_NAME);
    let display = wide("Suigin service");
    let line = wide(format!("\"{}\" run", exe.display()));
    // SAFETY: the strings end in NUL; null account means LocalSystem.
    let handle = unsafe {
        CreateServiceW(
            manager.0,
            name.as_ptr(),
            display.as_ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            line.as_ptr(),
            null(),
            null_mut(),
            null(),
            null(),
            null(),
        )
    };
    if handle.is_null() {
        return Err(said("The service could not be created"));
    }
    let service = Handle(handle);
    let restart = |seconds: u32| SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: seconds * 1000,
    };
    let mut actions = [restart(5), restart(30), restart(120)];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 24 * 60 * 60,
        lpRebootMsg: null_mut(),
        lpCommand: null_mut(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    // SAFETY: `failure` and the actions it points to outlive the call.
    let set = unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            (&raw const failure).cast(),
        )
    };
    if set == 0 {
        return Err(said("Restarting after a failure could not be set"));
    }
    Ok(())
}

/// Stops and removes the service. Not installed counts as done.
pub(crate) fn delete(manager: &Handle) -> Result<(), String> {
    const DELETE: u32 = 0x0001_0000;
    let service = match open(manager, SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE) {
        Ok(service) => service,
        Err(error) if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => {
            return Ok(());
        }
        Err(error) => return Err(format!("The service: {error}")),
    };
    // One that does not stop is still marked for removal.
    stop_and_wait(&service);
    // SAFETY: opened with the right to delete.
    if unsafe { DeleteService(service.0) } == 0 {
        return Err(said("The service could not be removed"));
    }
    Ok(())
}

static STOP: OnceLock<watch::Sender<bool>> = OnceLock::new();
/// The status handle, as an address so that it can be shared.
static STATUS: OnceLock<usize> = OnceLock::new();

fn report(state: u32, exit: u32) {
    let Some(&handle) = STATUS.get() else {
        return;
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 10_000,
    };
    // SAFETY: the handle came from the registration; `status` is complete.
    unsafe { SetServiceStatus(handle as SERVICE_STATUS_HANDLE, &status) };
}

unsafe extern "system" fn control(code: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            if let Some(stop) = STOP.get() {
                stop.send_replace(true);
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// How long before a taken pipe name is tried again.
const PIPE_PAUSE: Duration = Duration::from_secs(30);

/// What the install left. The app is not looked at here: it is checked on each
/// start, so that one that is missing does not stop the service.
fn installed(folders: &Folders) -> Result<(Config, Vec<u8>), &'static str> {
    let config = config::read(&folders.config()).map_err(|_| "the settings cannot be read")?;
    let token = std::fs::read(folders.token()).map_err(|_| "the token cannot be read")?;
    if token.len() != TOKEN_BYTES {
        return Err("the token has the wrong size");
    }
    Ok((config, token))
}

/// Serves the pipe until told to stop.
fn work() -> Result<(), &'static str> {
    let folders = Folders::find().map_err(|_| "the folders are unknown")?;
    check_private(&folders.data).map_err(|_| "the data folder is not safe")?;
    check_private(&folders.program).map_err(|_| "the program folder is not safe")?;
    let note = |words| {
        // There is nowhere else to say that the log cannot be written.
        let _ = log::line(&folders.log(), words);
    };
    let (config, token) = installed(&folders)?;
    let mut gate = Gate::new(token.into());
    let app = ConsoleApp(config);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "no background thread")?;
    let mut stop = STOP.get_or_init(|| watch::Sender::new(false)).subscribe();
    runtime.block_on(async {
        report(SERVICE_RUNNING, NO_ERROR);
        note("the service started");
        let taken = || note("the pipe could not be made; trying again");
        let server =
            pipe::listen_when_free(pipe::NAME, pipe::ACCESS, PIPE_PAUSE, &mut stop, taken).await;
        if let Some(server) = server {
            pipe::serve(server, stop, |bytes| {
                let (answer, words) = gate.handle(bytes, Instant::now(), &app);
                note(words);
                answer
            })
            .await;
        }
        note("the service stopped");
        Ok(())
    })
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    STOP.get_or_init(|| watch::Sender::new(false));
    let name = wide(SERVICE_NAME);
    // SAFETY: the name ends in NUL and `control` has the required shape.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), null()) };
    if handle.is_null() {
        return;
    }
    // Set once: Windows calls this once.
    let _ = STATUS.set(handle as usize);
    report(SERVICE_START_PENDING, NO_ERROR);
    match work() {
        Ok(()) => report(SERVICE_STOPPED, NO_ERROR),
        Err(why) => {
            if let Ok(folders) = Folders::find()
                && check_private(&folders.data).is_ok()
            {
                let _ = log::line(&folders.log(), why);
            }
            // Ending without saying stopped is what starts the recovery.
            std::process::exit(1);
        }
    }
}

/// What the manager runs.
pub(crate) fn run() -> Result<(), String> {
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: the table ends in an empty entry and outlives the dispatcher,
    // which returns when the service has stopped.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(said("`run` is for Windows to use"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
