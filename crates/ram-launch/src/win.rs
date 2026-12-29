//! The Windows calls that have no safe wrapper.

#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_INVALID_HANDLE, FILETIME, GetLastError, HANDLE,
};
use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
use windows_sys::Win32::System::Threading::{CreateMutexW, GetProcessTimes};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Whether the drive with this letter is on another computer.
pub(crate) fn is_network_drive(letter: u8) -> bool {
    /// `DRIVE_REMOTE`, for which windows-sys wants another feature.
    const REMOTE: u32 = 4;
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: `root` is a NUL-terminated string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == REMOTE }
}

/// Creates a named mutex without owning it. `Ok(None)` when the name is taken,
/// by a mutex or by any other kind of object. The handle is not inheritable.
pub(crate) fn create_new_mutex(name: &str) -> io::Result<Option<OwnedHandle>> {
    let name = wide(name);
    // SAFETY: the name is NUL-terminated and outlives the call. Null security
    // attributes are allowed and make the handle non-inheritable.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: reads this thread's last error, set by the call above.
    let error = unsafe { GetLastError() };
    if handle.is_null() {
        return match error {
            ERROR_INVALID_HANDLE | ERROR_ACCESS_DENIED => Ok(None),
            _ => Err(io::Error::from_raw_os_error(error.cast_signed())),
        };
    }
    // SAFETY: the handle is valid, new and owned by nothing else.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    Ok((error != ERROR_ALREADY_EXISTS).then_some(handle))
}

fn creation_time(process: HANDLE) -> io::Result<u64> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the caller passes a live process handle with query rights, and
    // the four pointers are to writable FILETIMEs.
    let ok = unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// When a process we started was created, as FILETIME units.
pub(crate) fn started_at(child: &Child) -> io::Result<u64> {
    creation_time(child.as_raw_handle())
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetPriorityClass, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub(crate) fn create_event(name: &str) -> OwnedHandle {
        let name = wide(name);
        // SAFETY: the name is NUL-terminated and outlives the call.
        let handle = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
        assert!(!handle.is_null());
        // SAFETY: the handle is valid, new and owned by nothing else.
        unsafe { OwnedHandle::from_raw_handle(handle) }
    }

    pub(crate) fn inheritable(handle: &OwnedHandle) -> bool {
        let mut flags = 0;
        // SAFETY: the handle is live and `flags` is writable.
        let ok = unsafe { GetHandleInformation(handle.as_raw_handle(), &mut flags) };
        assert_ne!(ok, 0);
        flags & HANDLE_FLAG_INHERIT != 0
    }

    /// Creation time and priority class of a running process.
    pub(crate) fn inspect(pid: u32) -> (u64, u32) {
        // SAFETY: asks for limited query rights on a PID; no pointers.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        assert!(!handle.is_null());
        // SAFETY: the handle is valid, new and owned by nothing else.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        // SAFETY: the handle is live and has query rights.
        let priority = unsafe { GetPriorityClass(handle.as_raw_handle()) };
        (creation_time(handle.as_raw_handle()).unwrap(), priority)
    }
}
