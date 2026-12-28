//! The UAC policy values in the registry.

use std::io;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};

use super::security::wide;
use crate::uac::Policy;

const KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";

fn done(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

pub(crate) struct Policies;

impl Policy for Policies {
    fn read(&self, name: &str) -> io::Result<Option<u32>> {
        let (key, name) = (wide(KEY), wide(name));
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: the strings end in NUL; `value` holds the `size` bytes.
        let code = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&raw mut value).cast(),
                &mut size,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        done(code).map(|()| Some(value))
    }

    fn write(&self, name: &str, value: Option<u32>) -> io::Result<()> {
        let (key, name) = (wide(KEY), wide(name));
        let code = match &value {
            // SAFETY: the strings end in NUL; the data is four live bytes.
            Some(value) => unsafe {
                RegSetKeyValueW(
                    HKEY_LOCAL_MACHINE,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_DWORD,
                    std::ptr::from_ref(value).cast(),
                    4,
                )
            },
            // SAFETY: the strings end in NUL and outlive the call.
            None => unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr()) },
        };
        match code {
            ERROR_FILE_NOT_FOUND if value.is_none() => Ok(()),
            code => done(code),
        }
    }
}
