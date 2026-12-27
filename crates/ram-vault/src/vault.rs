//! [`FileVault`]: the live file, its backups and the lock.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use ram_core::VaultError;
use ram_core::traits::{Backup, Vault, VaultData, VaultKey};
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime};

use crate::format::{self, KdfParams};
use crate::{disk, read_bounded, win};

const LIVE: &str = "vault.ram";
const LOCK: &str = "vault.lock";
const BACKUPS: &str = "backups";
const TEMP_PREFIX: &str = "vault.ram.tmp-";
const KEPT_BACKUPS: usize = 10;

const STAMP: &[BorrowedFormatItem<'_>] = format_description!(
    "vault-[year][month][day]T[hour][minute][second].[subsecond digits:9]Z.ram"
);

/// The account file in one folder. The first call other than `exists` locks the
/// folder until the value is dropped.
pub struct FileVault {
    dir: PathBuf,
    lock: Mutex<Option<File>>,
    kdf: KdfParams,
}

impl FileVault {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            lock: Mutex::new(None),
            kdf: KdfParams::default(),
        }
    }

    /// Takes the folder lock on first use. The guard also keeps this process's
    /// own calls from overlapping.
    fn locked(&self) -> Result<MutexGuard<'_, Option<File>>, VaultError> {
        let mut guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_none() {
            fs::create_dir_all(&self.dir)?;
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.dir.join(LOCK))?;
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Err(VaultError::InUse),
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
            self.remove_stale_temps();
            *guard = Some(file);
        }
        Ok(guard)
    }

    /// Only our own temp names, and only while holding the lock, so no writer
    /// can still be using them. A file that cannot be removed is retried at the
    /// next start and is never read.
    fn remove_stale_temps(&self) {
        remove_matching(&self.dir, |name| name.starts_with(TEMP_PREFIX));
        remove_matching(&self.dir.join(BACKUPS), |name| {
            name.starts_with("vault-") && name.ends_with(".tmp")
        });
    }

    /// Backup names and times, newest first.
    fn backup_names(&self) -> Result<Vec<(String, OffsetDateTime)>, VaultError> {
        let entries = match fs::read_dir(self.dir.join(BACKUPS)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut found = Vec::new();
        for entry in entries {
            if let Ok(name) = entry?.file_name().into_string()
                && let Some(taken_at) = parse_stamp(&name)
            {
                found.push((name, taken_at));
            }
        }
        found.sort_by_key(|(_, taken_at)| std::cmp::Reverse(*taken_at));
        Ok(found)
    }

    /// Copies the live bytes into a new backup and returns its path.
    fn back_up(&self, live: &[u8]) -> Result<PathBuf, VaultError> {
        let folder = self.dir.join(BACKUPS);
        fs::create_dir_all(&folder)?;
        let mut taken_at = OffsetDateTime::now_utc();
        // Stays the newest even if the clock was set back, or rotation would
        // delete it first.
        if let Some((_, newest)) = self.backup_names()?.first() {
            taken_at = taken_at.max(*newest + Duration::from_nanos(1));
        }
        let name = taken_at
            .format(STAMP)
            .map_err(|_| io::Error::other("the system clock is out of range"))?;
        let target = folder.join(&name);
        let temp = folder.join(format!("{name}.tmp"));
        let written = write_new(&temp, live).and_then(|()| replace(&temp, &target));
        if let Err(error) = written {
            discard(&temp);
            return Err(error.into());
        }
        Ok(target)
    }
}

impl Vault for FileVault {
    fn exists(&self) -> bool {
        // "Cannot tell" counts as present, so nobody starts a new vault over it.
        self.dir.join(LIVE).try_exists().unwrap_or(true)
    }

    fn needs_password(&self) -> Result<bool, VaultError> {
        let _lock = self.locked()?;
        format::needs_password(&read_bounded(&self.dir.join(LIVE))?)
    }

    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        let _lock = self.locked()?;
        disk::decode(&format::open(&read_bounded(&self.dir.join(LIVE))?, key)?)
    }

    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        let _lock = self.locked()?;
        let live_path = self.dir.join(LIVE);
        let live = match read_bounded(&live_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        if let Some(live) = &live {
            format::check_not_newer(live)?;
        }

        let (sealed, data_key) = format::seal(disk::encode(data)?, key, self.kdf)?;
        let suffix = u64::from_le_bytes(format::random()?);
        let temp = self.dir.join(format!("{TEMP_PREFIX}{suffix:016x}"));

        let result = (|| {
            write_new(&temp, &sealed)?;
            let read_back = read_bounded(&temp)?;
            let plain = format::open_with(&read_back, &data_key);
            if *read_back != sealed || plain.is_none_or(|plain| disk::decode(&plain).is_err()) {
                return Err(VaultError::VerifyFailed);
            }
            let backup = live.as_ref().map(|live| self.back_up(live)).transpose()?;
            if let Err(error) = replace(&temp, &live_path) {
                // Nothing changed, so this backup would only push out an older one.
                if let Some(backup) = backup {
                    discard(&backup);
                }
                return Err(error.into());
            }
            Ok(())
        })();

        if result.is_err() {
            discard(&temp);
        } else if let Ok(names) = self.backup_names() {
            // The data is saved by now; a failed clean-up only leaves extra
            // backups for the next save to remove.
            for (name, _) in names.into_iter().skip(KEPT_BACKUPS) {
                discard(&self.dir.join(BACKUPS).join(name));
            }
        }
        result
    }

    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        let _lock = self.locked()?;
        self.backup_names()?
            .into_iter()
            .map(|(name, taken_at)| {
                let bytes = fs::metadata(self.dir.join(BACKUPS).join(&name))?.len();
                Ok(Backup {
                    name,
                    taken_at,
                    bytes,
                })
            })
            .collect()
    }

    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        let _lock = self.locked()?;
        // Only names we write, so a name cannot point outside the folder.
        if parse_stamp(name).is_none() {
            return Err(VaultError::Corrupt("unknown backup"));
        }
        let file = read_bounded(&self.dir.join(BACKUPS).join(name))?;
        disk::decode(&format::open(&file, key)?)
    }
}

fn parse_stamp(name: &str) -> Option<OffsetDateTime> {
    let taken_at = PrimitiveDateTime::parse(name, STAMP).ok()?.assume_utc();
    (taken_at.format(STAMP).ok()? == name).then_some(taken_at)
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Virus scanners and indexers can hold the target open for a moment.
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    // The verbatim form lifts the path length limit.
    let folder = fs::canonicalize(to.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let name = |path: &Path| path.file_name().map(|name| folder.join(name));
    let (Some(from), Some(to)) = (name(from), name(to)) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut wait = Duration::from_millis(5);
    loop {
        match win::replace(&from, &to) {
            // Access denied, sharing violation, lock violation.
            Err(error)
                if matches!(error.raw_os_error(), Some(5 | 32 | 33))
                    && wait < Duration::from_millis(500) =>
            {
                thread::sleep(wait);
                wait *= 2;
            }
            other => return other,
        }
    }
}

/// Removes a file that nothing depends on.
fn discard(path: &Path) {
    let _ = fs::remove_file(path);
}

fn remove_matching(folder: &Path, stale: impl Fn(&str) -> bool) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_str().is_some_and(&stale) {
            discard(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests;
