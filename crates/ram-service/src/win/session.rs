//! Starting and finding the app in the console session, from session 0.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId, WTSQueryUserToken,
};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, OpenProcess, PROCESS_INFORMATION,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    STARTUPINFOW,
};

use super::security::{token_user, wide};
use crate::config::{self, Config};
use crate::protocol::AppControl;

fn console() -> Result<u32, &'static str> {
    // SAFETY: takes nothing.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return Err("nobody is at the console");
    }
    Ok(session)
}

/// The signed-in user's token, refused unless it is the installer's.
fn user_token(owner: &str) -> Result<OwnedHandle, &'static str> {
    let mut token = null_mut();
    // SAFETY: `token` is a live local. Works only for LocalSystem.
    if unsafe { WTSQueryUserToken(console()?, &mut token) } == 0 {
        return Err("nobody is signed in at the console");
    }
    // SAFETY: just opened, and owned by nobody else.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    if token_user(token.as_raw_handle()).as_deref() != Ok(owner) {
        return Err("the signed-in user is not the one who installed the service");
    }
    Ok(token)
}

struct Environment(*mut c_void);

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: made by `CreateEnvironmentBlock`, freed once.
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

/// Runs the app as the console user, on that user's desktop.
fn run(config: &Config, argument: Option<&str>) -> Result<(), &'static str> {
    config::check(&config.app).map_err(|_| "the app did not pass its check")?;
    let token = user_token(&config.owner)?;
    let mut block = null_mut();
    // SAFETY: the token is open; nothing of ours is inherited.
    if unsafe { CreateEnvironmentBlock(&mut block, token.as_raw_handle(), 0) } == 0 {
        return Err("the user's environment could not be made");
    }
    let environment = Environment(block);
    let exe = wide(&config.app);
    let folder = wide(config.app.parent().unwrap_or_else(|| Path::new(r"C:\")));
    let mut line = std::ffi::OsString::from("\"");
    line.push(&config.app);
    line.push("\"");
    if let Some(argument) = argument {
        line.push(" ");
        line.push(argument);
    }
    let mut line = wide(line);
    let mut desktop = wide(r"winsta0\default");
    // SAFETY: an all-zero value is valid for both plain structures.
    let (mut startup, mut made): (STARTUPINFOW, PROCESS_INFORMATION) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    startup.lpDesktop = desktop.as_mut_ptr();
    // SAFETY: every string ends in NUL, `line` and `desktop` are writable, the
    // token and environment are alive and no handle is inherited.
    let started = unsafe {
        CreateProcessAsUserW(
            token.as_raw_handle(),
            exe.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            environment.0,
            folder.as_ptr(),
            &startup,
            &mut made,
        )
    };
    if started == 0 {
        return Err("Windows would not start the app");
    }
    // SAFETY: both were just returned to us and are closed once.
    drop(unsafe {
        (
            OwnedHandle::from_raw_handle(made.hProcess),
            OwnedHandle::from_raw_handle(made.hThread),
        )
    });
    Ok(())
}

/// Whether a process of the console session runs `app`.
fn runs(app: &Path) -> Result<bool, &'static str> {
    let session = console()?;
    // SAFETY: takes no pointers.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err("the processes could not be listed");
    }
    // SAFETY: just created, and owned by nobody else.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    // SAFETY: an all-zero value is valid for this plain structure.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: the snapshot is open and `entry` has its size set.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        let mut theirs = u32::MAX;
        // SAFETY: `theirs` is a live local.
        unsafe { ProcessIdToSessionId(entry.th32ProcessID, &mut theirs) };
        if theirs == session && image_is(entry.th32ProcessID, app) {
            return Ok(true);
        }
        // SAFETY: as for the first.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Ok(false)
}

fn image_is(process: u32, app: &Path) -> bool {
    // SAFETY: a failed open returns null, which is checked.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if handle.is_null() {
        return false;
    }
    // SAFETY: just opened, and owned by nobody else.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut name = [0u16; 1024];
    let mut length = name.len() as u32;
    // SAFETY: the buffer holds `length` units.
    let read = unsafe {
        QueryFullProcessImageNameW(
            handle.as_raw_handle(),
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut length,
        )
    };
    read != 0
        && app.to_str().is_some_and(|app| {
            String::from_utf16_lossy(&name[..length as usize]).eq_ignore_ascii_case(app)
        })
}

/// The app as installed. Stopping asks it to close, which saves first.
pub(crate) struct ConsoleApp(pub Config);

impl AppControl for ConsoleApp {
    fn running(&self) -> Result<bool, &'static str> {
        runs(&self.0.app)
    }
    fn start(&self) -> Result<(), &'static str> {
        run(&self.0, None)
    }
    fn stop(&self) -> Result<(), &'static str> {
        run(&self.0, Some("--quit"))
    }
}
