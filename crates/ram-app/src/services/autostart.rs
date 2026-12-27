//! Start with Windows: one value in the user's `Run` key.

use std::io;
use std::path::Path;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Suigin";

pub(crate) trait Autostart: Send + Sync {
    fn current(&self) -> io::Result<Option<String>>;
    /// `None` removes the entry.
    fn set(&self, command: Option<&str>) -> io::Result<()>;
}

/// Makes the entry match the setting. Writing only on a difference also repairs
/// the path after the program was moved.
pub(crate) fn apply(autostart: &dyn Autostart, wanted: bool, exe: &Path) -> io::Result<()> {
    let command = wanted.then(|| format!("\"{}\"", exe.display()));
    // An entry that cannot be read is overwritten.
    match autostart.current() {
        Ok(now) if now == command => Ok(()),
        _ => autostart.set(command.as_deref()),
    }
}

/// A key below `HKEY_CURRENT_USER`, so no administrator rights are needed.
pub(crate) struct RunKey(String);

impl RunKey {
    pub fn user() -> Self {
        Self(RUN_KEY.to_owned())
    }
}

impl Autostart for RunKey {
    fn current(&self) -> io::Result<Option<String>> {
        win::read(&self.0, VALUE)
    }

    fn set(&self, command: Option<&str>) -> io::Result<()> {
        match command {
            Some(command) => win::write(&self.0, VALUE, command),
            None => win::delete(&self.0, VALUE),
        }
    }
}

mod win {
    #![allow(unsafe_code)]

    use std::io;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn check(status: u32) -> io::Result<()> {
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }

    pub fn read(key: &str, value: &str) -> io::Result<Option<String>> {
        let (key, value) = (wide(key), wide(value));
        // Longer than any path Windows accepts in the Run key.
        let mut buffer = [0u16; 2048];
        let mut bytes = size_of_val(&buffer) as u32;
        // SAFETY: the names end in NUL, and `bytes` is the size of `buffer`.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        let text = buffer.split(|&unit| unit == 0).next().unwrap_or_default();
        Ok(Some(String::from_utf16_lossy(text)))
    }

    pub fn write(key: &str, value: &str, data: &str) -> io::Result<()> {
        let (key, value, data) = (wide(key), wide(value), wide(data));
        // SAFETY: all three end in NUL, and the size is that of `data` in bytes.
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        })
    }

    pub fn delete(key: &str, value: &str) -> io::Result<()> {
        let (key, value) = (wide(key), wide(value));
        // SAFETY: both names end in NUL.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        check(status)
    }

    /// Removes a key a test made.
    #[cfg(test)]
    pub fn delete_key(key: &str) {
        use windows_sys::Win32::System::Registry::RegDeleteKeyW;
        let key = wide(key);
        // SAFETY: the name ends in NUL.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key of its own, removed again even when the test fails.
    struct Scratch(RunKey);

    impl Drop for Scratch {
        fn drop(&mut self) {
            win::delete_key(&self.0.0);
        }
    }

    #[test]
    fn the_entry_follows_the_setting_and_the_program() {
        let key = format!(r"Software\suigin-test-{}", uuid::Uuid::new_v4().simple());
        let scratch = Scratch(RunKey(key));
        let run = &scratch.0;
        let (old, new) = (
            Path::new(r"C:\old\app.exe"),
            Path::new(r"C:\new dir\app.exe"),
        );

        apply(run, false, old).unwrap();
        assert_eq!(run.current().unwrap(), None);
        apply(run, true, old).unwrap();
        assert_eq!(
            run.current().unwrap().as_deref(),
            Some(r#""C:\old\app.exe""#)
        );
        // The program was moved.
        apply(run, true, new).unwrap();
        assert_eq!(
            run.current().unwrap().as_deref(),
            Some(r#""C:\new dir\app.exe""#)
        );
        apply(run, false, new).unwrap();
        assert_eq!(run.current().unwrap(), None);
    }
}
