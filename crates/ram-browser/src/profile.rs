//! Profile folders under the caller's base folder: one per account and one
//! shared by new sign-ins.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use ram_core::AccountId;

use crate::error::BrowserError;

pub(crate) const SIGN_IN: &str = "sign-in";

fn io(error: std::io::Error) -> BrowserError {
    BrowserError::Profile(error.kind())
}

/// Claims a profile until the returned file is dropped or the process ends.
/// The lock file sits beside the folder, so it survives deleting the folder.
pub(crate) fn lock(folder: &Path) -> Result<File, BrowserError> {
    if let Some(base) = folder.parent() {
        fs::create_dir_all(base).map_err(io)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.with_extension("lock"))
        .map_err(io)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(BrowserError::ProfileInUse),
        Err(TryLockError::Error(error)) => Err(io(error)),
    }
}

/// Deletes `base/<account>`. Refused if that resolves to somewhere else, as
/// when it has been replaced by a link.
pub(crate) fn delete(base: &Path, account: AccountId) -> Result<(), BrowserError> {
    let folder: PathBuf = base.join(account.to_string());
    match fs::symlink_metadata(&folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io(error)),
        Ok(_) => {}
    }
    let real_base = base.canonicalize().map_err(io)?;
    let real = folder.canonicalize().map_err(io)?;
    if real != real_base.join(account.to_string()) {
        return Err(BrowserError::OutsideProfileFolder);
    }
    let lock = lock(&folder)?;
    // WebView2 can hold files for a moment after its window has closed.
    let mut attempts = 0;
    while let Err(error) = fs::remove_dir_all(&folder) {
        attempts += 1;
        if attempts == 25 {
            return Err(io(error));
        }
        thread::sleep(Duration::from_millis(200));
    }
    drop(lock);
    // A leftover empty lock file is harmless.
    let _ = fs::remove_file(folder.with_extension("lock"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_claimed_once_and_deleted_with_its_contents() {
        let base = tempfile::tempdir().unwrap();
        let account = AccountId::random();
        let folder = base.path().join(account.to_string());
        fs::create_dir_all(folder.join("EBWebView")).unwrap();

        let held = lock(&folder).unwrap();
        assert_eq!(lock(&folder).unwrap_err(), BrowserError::ProfileInUse);
        assert_eq!(
            delete(base.path(), account),
            Err(BrowserError::ProfileInUse)
        );
        drop(held);

        delete(base.path(), account).unwrap();
        assert!(!folder.exists());
        delete(base.path(), account).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn deletion_refuses_a_link_that_leads_outside_the_base() {
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("keep"), "x").unwrap();
        let account = AccountId::random();
        let link = base.path().join(account.to_string());
        // A junction, which unlike a symlink needs no special rights.
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink failed");

        assert_eq!(
            delete(base.path(), account),
            Err(BrowserError::OutsideProfileFolder)
        );
        assert!(outside.path().join("keep").exists());
        fs::remove_dir(&link).unwrap();
    }
}
