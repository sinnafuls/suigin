//! [`FileVault`]: the live file, its backups and the lock.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use ram_core::traits::{Backup, Vault, VaultData, VaultKey};
use ram_core::{AccountRecord, SecretString, VaultError};
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime};
use zeroize::Zeroizing;

use crate::format::{self, KdfParams};
use crate::{disk, export, read_bounded, win};

const LIVE: &str = "vault.ram";
const LOCK: &str = "vault.lock";
const BACKUPS: &str = "backups";
const TEMP_PREFIX: &str = "vault.ram.tmp-";
const SET_ASIDE_PREFIX: &str = "vault.ram.set-aside-";
const MISSING: &str = "the file is missing";
const KEPT_BACKUPS: usize = 10;
/// The backups made before accounts were removed or the layout changed, counted apart from the others.
const KEPT_PINNED: usize = 50;
const PINNED_PREFIX: &str = "removed-";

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
            (name.starts_with("vault-") || name.starts_with(PINNED_PREFIX))
                && name.ends_with(".tmp")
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

    /// The live file. Gone while backups exist is damage, not a first run.
    fn read_live(&self) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        match read_bounded(&self.dir.join(LIVE)) {
            Err(error)
                if error.kind() == io::ErrorKind::NotFound && !self.backup_names()?.is_empty() =>
            {
                Err(VaultError::Corrupt(MISSING))
            }
            read => Ok(read?),
        }
    }

    /// The path and bytes of one backup.
    fn backup(&self, name: &str) -> Result<(PathBuf, Zeroizing<Vec<u8>>), VaultError> {
        // Only names we write, so a name cannot point outside the folder.
        if parse_stamp(name).is_none() {
            return Err(VaultError::Corrupt("unknown backup"));
        }
        let path = self.dir.join(BACKUPS).join(name);
        let bytes = read_bounded(&path)?;
        Ok((path, bytes))
    }

    /// Seals one backup under `new`, over itself and only once the new file has
    /// been read back. A backup already under `new` is left as it is.
    fn reseal(&self, name: &str, old: &VaultKey, new: &VaultKey) -> Result<(), VaultError> {
        let (path, file) = self.backup(name)?;
        let plain = match format::open(&file, old) {
            Ok(plain) => plain,
            Err(error) => return format::open(&file, new).map(drop).map_err(|_| error),
        };
        disk::decode(&plain)?;
        let (sealed, data_key) = format::seal(plain, new, self.kdf)?;
        let temp = path.with_file_name(format!("{name}.tmp"));
        // Left by an interrupted run; the backup itself is still in place.
        discard(&temp);
        let result = write_verified(&temp, &sealed, &data_key)
            .and_then(|()| replace(&temp, &path).map_err(Into::into));
        if result.is_err() {
            discard(&temp);
        }
        result
    }

    /// A name for a new temporary or set-aside file that nothing else has.
    fn unique(&self, prefix: &str) -> Result<PathBuf, VaultError> {
        let suffix = u64::from_le_bytes(format::random()?);
        Ok(self.dir.join(format!("{prefix}{suffix:016x}")))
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

    /// Removes all but the newest `keep` of the pinned or the ordinary backups.
    fn rotate(&self, pinned: bool, keep: usize) {
        let Ok(names) = self.backup_names() else {
            return;
        };
        let names = names.into_iter().map(|(name, _)| name);
        let of_kind = names.filter(|name| name.starts_with(PINNED_PREFIX) == pinned);
        for name in of_kind.skip(keep) {
            discard(&self.dir.join(BACKUPS).join(name));
        }
    }

    /// Replaces the live file, keeping the version before as a backup when
    /// `keep` is set.
    fn write(&self, data: &VaultData, key: &VaultKey, keep: bool) -> Result<(), VaultError> {
        let _lock = self.locked()?;
        let live_path = self.dir.join(LIVE);
        let live = match read_bounded(&live_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        match &live {
            Some(live) => format::check_not_newer(live)?,
            // Would look like a fresh start and, save by save, push out the
            // backups that still hold the accounts.
            None if data.accounts.is_empty() && !self.backup_names()?.is_empty() => {
                return Err(VaultError::Corrupt(MISSING));
            }
            None => {}
        }

        let (sealed, data_key) = format::seal(disk::encode(data)?, key, self.kdf)?;
        let temp = self.unique(TEMP_PREFIX)?;

        let result = (|| {
            write_verified(&temp, &sealed, &data_key)?;
            let previous = live.as_ref().filter(|_| keep);
            let backup = previous.map(|live| self.back_up(live)).transpose()?;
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
        } else {
            // The data is saved by now; a failed clean-up only leaves extra
            // backups for the next save to remove.
            self.rotate(false, KEPT_BACKUPS);
        }
        result
    }
}

impl Vault for FileVault {
    fn write_export(
        &self,
        file: &Path,
        records: &[AccountRecord],
        password: &SecretString,
    ) -> Result<(), VaultError> {
        export::write(file, records, password, self.kdf)
    }

    fn read_export(
        &self,
        file: &Path,
        password: &SecretString,
    ) -> Result<Vec<AccountRecord>, VaultError> {
        export::read(file, password)
    }

    fn exists(&self) -> bool {
        // "Cannot tell" counts as present, so nobody starts a new vault over it.
        self.dir.join(LIVE).try_exists().unwrap_or(true)
            || self.backup_names().map_or(true, |names| !names.is_empty())
    }

    fn needs_password(&self) -> Result<bool, VaultError> {
        let _lock = self.locked()?;
        format::needs_password(&self.read_live()?)
    }

    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        let _lock = self.locked()?;
        disk::decode(&format::open(&self.read_live()?, key)?)
    }

    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        self.write(data, key, true)
    }

    fn save_progress(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        self.write(data, key, false)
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

    fn pin_backup(&self, name: &str) -> Result<(), VaultError> {
        let _lock = self.locked()?;
        let Some(rest) = name.strip_prefix("vault-") else {
            return Err(VaultError::Corrupt("unknown backup"));
        };
        let path = self.backup(name)?.0;
        let pinned = path.with_file_name(format!("{PINNED_PREFIX}{rest}"));
        replace(&path, &pinned)?;
        self.rotate(true, KEPT_PINNED);
        Ok(())
    }

    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        let _lock = self.locked()?;
        disk::decode(&format::open(&self.backup(name)?.1, key)?)
    }

    fn recover(&self, name: &str, key: &VaultKey) -> Result<(), VaultError> {
        let _lock = self.locked()?;
        let file = self.backup(name)?.1;
        disk::decode(&format::open(&file, key)?)?;
        let live_path = self.dir.join(LIVE);
        let live_there = live_path.try_exists()?;
        // One that cannot be read at all is set aside like a damaged one.
        if live_there && let Ok(live) = read_bounded(&live_path) {
            format::check_not_newer(&live)?;
        }
        let temp = self.unique(TEMP_PREFIX)?;
        let result = (|| {
            write_new(&temp, &file)?;
            if *read_bounded(&temp)? != *file {
                return Err(VaultError::VerifyFailed);
            }
            // With no live file left, nothing is backed up or rotated. Stopping
            // here leaves a missing file beside backups, which is reported.
            if live_there {
                fs::rename(&live_path, self.unique(SET_ASIDE_PREFIX)?)?;
            }
            Ok(replace(&temp, &live_path)?)
        })();
        if result.is_err() {
            discard(&temp);
        }
        result
    }

    fn set_aside(&self) -> Result<(), VaultError> {
        let _lock = self.locked()?;
        // The live file first: stopping in between is still reported as damage.
        let live = self.dir.join(LIVE);
        if live.try_exists()? {
            fs::rename(&live, self.unique(SET_ASIDE_PREFIX)?)?;
        }
        let backups = self.dir.join(BACKUPS);
        if backups.try_exists()? {
            fs::rename(&backups, self.unique("backups-set-aside-")?)?;
        }
        Ok(())
    }

    fn reseal_backups(&self, old: &VaultKey, new: &VaultKey) -> Result<Vec<String>, VaultError> {
        let _lock = self.locked()?;
        Ok(self
            .backup_names()?
            .into_iter()
            .filter_map(|(name, _)| self.reseal(&name, old, new).is_err().then_some(name))
            .collect())
    }
}

/// When a backup, pinned or not, was taken. `None` for any other name.
fn parse_stamp(name: &str) -> Option<OffsetDateTime> {
    let pinned = name.strip_prefix(PINNED_PREFIX);
    let name = &pinned.map_or_else(|| name.to_owned(), |rest| format!("vault-{rest}"));
    let taken_at = PrimitiveDateTime::parse(name, STAMP).ok()?.assume_utc();
    (taken_at.format(STAMP).ok()? == *name).then_some(taken_at)
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Writes a new file and checks that what is on disk opens again.
fn write_verified(path: &Path, sealed: &[u8], key: &format::DataKey) -> Result<(), VaultError> {
    write_new(path, sealed)?;
    let read_back = read_bounded(path)?;
    let plain = format::open_with(&read_back, key);
    if *read_back != *sealed || plain.is_none_or(|plain| disk::decode(&plain).is_err()) {
        return Err(VaultError::VerifyFailed);
    }
    Ok(())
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
