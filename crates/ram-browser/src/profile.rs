//! Profile folders under the caller's base folder: one per account, one shared
//! by new sign-ins, and temporary ones that are deleted after use.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use ram_core::AccountId;

use crate::error::BrowserError;

pub(crate) const SIGN_IN: &str = "sign-in";
const TEMPORARY: &str = "temporary-";

pub(crate) fn temporary() -> String {
    format!("{TEMPORARY}{}", AccountId::random())
}

/// What a folder name says it is.
fn account(name: &str) -> Option<AccountId> {
    let id = name.parse().ok().map(AccountId)?;
    // Other spellings of an ID are not ours.
    (id.to_string() == name).then_some(id)
}

/// Profiles that no account in `known` has and no window uses, and temporary
/// ones that were left behind.
pub(crate) fn leftovers(base: &Path, known: &[AccountId]) -> Result<Vec<String>, BrowserError> {
    let entries = match fs::read_dir(base) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(io)?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io)?;
        // A link is not a folder here.
        if !entry.file_type().map_err(io)?.is_dir() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let ours = match name.strip_prefix(TEMPORARY) {
            Some(id) => account(id).is_some(),
            None => account(&name).is_some_and(|id| !known.contains(&id)),
        };
        if ours && lock(&base.join(&name)).is_ok() {
            found.push(name);
        }
    }
    Ok(found)
}

/// Deletes the temporary profiles that an earlier run left behind.
pub(crate) fn sweep_temporary(base: &Path) {
    for name in leftovers(base, &[]).unwrap_or_default() {
        if name.starts_with(TEMPORARY) {
            // Still listed as a leftover when it fails.
            let _ = delete(base, &name);
        }
    }
}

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

/// Deletes the profile `name` in `base`. Refused if that resolves to somewhere else, as
/// when it has been replaced by a link.
pub(crate) fn delete(base: &Path, name: &str) -> Result<(), BrowserError> {
    let folder: PathBuf = base.join(name);
    match fs::symlink_metadata(&folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io(error)),
        Ok(_) => {}
    }
    let real_base = base.canonicalize().map_err(io)?;
    let real = folder.canonicalize().map_err(io)?;
    if real != real_base.join(name) {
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
            delete(base.path(), &account.to_string()),
            Err(BrowserError::ProfileInUse)
        );
        drop(held);

        delete(base.path(), &account.to_string()).unwrap();
        assert!(!folder.exists());
        delete(base.path(), &account.to_string()).unwrap();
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
            delete(base.path(), &account.to_string()),
            Err(BrowserError::OutsideProfileFolder)
        );
        assert!(outside.path().join("keep").exists());
        fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn only_profiles_without_an_account_or_a_window_are_leftovers() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(leftovers(&base.path().join("none"), &[]).unwrap(), [""; 0]);
        let (known, gone, open) = (
            AccountId::random(),
            AccountId::random(),
            AccountId::random(),
        );
        let old = temporary();
        let names = [known, gone, open].map(|id| id.to_string());
        for name in names.iter().map(String::as_str) {
            fs::create_dir(base.path().join(name)).unwrap();
        }
        for name in [SIGN_IN, "something else", "temporary-mine", &old] {
            fs::create_dir(base.path().join(name)).unwrap();
        }
        let _window = lock(&base.path().join(open.to_string())).unwrap();
        let mut found = leftovers(base.path(), &[known]).unwrap();
        found.sort();
        let mut wanted = [gone.to_string(), old.clone()];
        wanted.sort();
        assert_eq!(found, wanted);

        sweep_temporary(base.path());
        assert!(!base.path().join(&old).exists());
        assert!(base.path().join(gone.to_string()).exists());
    }
}
