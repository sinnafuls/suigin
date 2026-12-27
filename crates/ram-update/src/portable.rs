//! Updating a portable copy: unpack beside it, then swap the files by renaming.
//!
//! A running program cannot be overwritten on Windows but can be renamed. Each
//! old file becomes `<name>.ram-old`, listed in a journal, so that a failed or
//! interrupted swap can be undone.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::Duration;

use zip::ZipArchive;

use crate::UpdateError;

pub(crate) const JOURNAL: &str = "update.journal";
const LOCK: &str = "update.lock";
const OLD: &str = ".ram-old";
const STAGING: &str = ".update-";
const SWAPPING: &str = "swapping";
const DONE: &str = "done";
const MAX_ENTRIES: usize = 200;
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;

pub(crate) type Rename<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

/// `zip` must already be verified.
pub(crate) fn install(zip: &[u8], exe: &Path) -> Result<(), UpdateError> {
    install_with(zip, exe, &rename)
}

pub(crate) fn install_with(zip: &[u8], exe: &Path, rename: Rename<'_>) -> Result<(), UpdateError> {
    let (folder, program) = split(exe)?;
    let _lock = lock(folder)?;
    settle(folder, rename)?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING)
        .tempdir_in(folder)?;
    let mut names = unpack(zip, staging.path())?;
    let at = names
        .iter()
        .position(|name| name.as_os_str().eq_ignore_ascii_case(program))
        .ok_or(UpdateError::BadPackage("it does not contain this program"))?;
    // Last, so the program is missing for as short a time as possible.
    let program = names.remove(at);
    names.push(program);
    swap(folder, staging.path(), names, rename)
}

/// Undoes an interrupted swap, or removes what a finished one left.
pub(crate) fn recover(exe: &Path) -> Result<(), UpdateError> {
    let (folder, _) = split(exe)?;
    if !folder.join(JOURNAL).exists() {
        return Ok(());
    }
    let _lock = lock(folder)?;
    settle(folder, &rename)
}

fn split(exe: &Path) -> io::Result<(&Path, &OsStr)> {
    match (exe.parent(), exe.file_name()) {
        (Some(folder), Some(name)) => Ok((folder, name)),
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}

fn lock(folder: &Path) -> Result<File, UpdateError> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(LOCK))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(UpdateError::Busy),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

/// A relative path made of ordinary names only.
fn is_plain(path: &Path) -> bool {
    path.components().next().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn unpack(zip: &[u8], into: &Path) -> Result<Vec<PathBuf>, UpdateError> {
    let bad = |_| UpdateError::BadPackage("it is not a readable zip");
    let mut archive = ZipArchive::new(Cursor::new(zip)).map_err(bad)?;
    if archive.len() > MAX_ENTRIES {
        return Err(UpdateError::BadPackage("too many files"));
    }
    let mut names = Vec::new();
    let mut room = MAX_UNPACKED;
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(bad)?;
        if entry.is_dir() {
            continue;
        }
        // The raw name is checked: `enclosed_name` quietly drops a drive or a
        // leading slash, and Windows drops trailing dots and spaces.
        let strict = entry.name().is_ok_and(|raw| {
            raw.split(['/', '\\'])
                .all(|part| !part.contains(':') && !part.ends_with(['.', ' ']) && !part.is_empty())
        });
        let name = entry
            .enclosed_name()
            .filter(|name| strict && is_plain(name) && !entry.is_symlink() && !reserved(name))
            .ok_or(UpdateError::BadPackage("a file has a forbidden name"))?;
        let target = into.join(&name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?;
        let written = io::copy(&mut entry.take(room + 1), &mut file)?;
        room = room
            .checked_sub(written)
            .ok_or(UpdateError::BadPackage("it unpacks to too much"))?;
        file.sync_all()?;
        names.push(name);
    }
    Ok(names)
}

/// Names the updater or the installer keeps for itself.
fn reserved(name: &Path) -> bool {
    let name = name.to_string_lossy().to_ascii_lowercase();
    name == JOURNAL || name == LOCK || name.ends_with(OLD) || name.starts_with("unins")
}

pub(crate) fn old(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(OLD);
    name.into()
}

/// One file of a swap, and whether it takes the place of an existing one.
struct Step {
    name: PathBuf,
    replaces: bool,
}

/// After the state, one line per file: `=` replaces a file, `+` adds one.
fn write_journal(folder: &Path, state: &str, steps: &[Step]) -> io::Result<()> {
    let mut text = format!("{state}\n");
    for step in steps {
        let name = step.name.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        text.push(if step.replaces { '=' } else { '+' });
        text.push_str(name);
        text.push('\n');
    }
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(folder.join(JOURNAL))?;
    Ok(())
}

// shortcut: a power cut between the two renames of the program leaves only its
// `.ram-old`; add a separate launcher if anyone ever reports it
fn swap(
    folder: &Path,
    staging: &Path,
    names: Vec<PathBuf>,
    rename: Rename<'_>,
) -> Result<(), UpdateError> {
    let mut steps = Vec::new();
    for name in names {
        let target = folder.join(&name);
        // An old copy from before must be gone, or an undo would bring it back.
        remove(&old(&target))?;
        let replaces = target.try_exists()?;
        steps.push(Step { name, replaces });
    }
    write_journal(folder, SWAPPING, &steps)?;
    let result = steps.iter().try_for_each(|step| {
        let target = folder.join(&step.name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if step.replaces {
            rename(&target, &old(&target))?;
        }
        rename(&staging.join(&step.name), &target)
    });
    let result = result.and_then(|()| write_journal(folder, DONE, &steps));
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            // What cannot be undone now stays in the journal for `recover`.
            let _ = undo(folder, &steps, rename);
            Err(error.into())
        }
    }
}

/// Puts every old file back and removes the added ones. Safe to run again.
fn undo(folder: &Path, steps: &[Step], rename: Rename<'_>) -> io::Result<()> {
    let mut result = Ok(());
    for (index, step) in steps.iter().enumerate().rev() {
        let target = folder.join(&step.name);
        let previous = old(&target);
        // A running program cannot be deleted, only moved out of the way.
        let discard = || {
            let aside = folder.join(format!("{STAGING}discard-{index}"));
            remove(&target).or_else(|_| rename(&target, &aside))
        };
        let undone = if !step.replaces {
            discard()
        } else if previous.exists() {
            discard().and_then(|()| rename(&previous, &target))
        } else {
            Ok(())
        };
        result = result.and(undone);
    }
    if result.is_ok() {
        fs::remove_file(folder.join(JOURNAL))?;
    }
    result
}

fn settle(folder: &Path, rename: Rename<'_>) -> Result<(), UpdateError> {
    let text = match fs::read_to_string(folder.join(JOURNAL)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            remove_staging(folder);
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let mut lines = text.lines();
    let state = lines.next();
    let steps: Vec<Step> = lines
        .filter_map(|line| {
            let (mark, name) = line.split_at_checked(1)?;
            let name = PathBuf::from(name);
            let replaces = mark == "=";
            (is_plain(&name) && (replaces || mark == "+")).then_some(Step { name, replaces })
        })
        .collect();
    if state == Some(SWAPPING) {
        undo(folder, &steps, rename)?;
    } else {
        // An old program that is still running cannot be deleted yet; the
        // journal then stays for the next start.
        let mut all = true;
        for step in &steps {
            all &= remove(&old(&folder.join(&step.name))).is_ok();
        }
        if all {
            fs::remove_file(folder.join(JOURNAL))?;
        }
    }
    remove_staging(folder);
    Ok(())
}

/// Staging folders of killed runs and files an undo moved aside.
fn remove_staging(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(STAGING))
        {
            let _ = fs::remove_dir_all(entry.path()).or_else(|_| fs::remove_file(entry.path()));
        }
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Virus scanners and indexers can hold a new file open for a moment.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut wait = Duration::from_millis(5);
    loop {
        match fs::rename(from, to) {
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
