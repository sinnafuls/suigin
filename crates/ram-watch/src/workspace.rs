//! Script host folders: finding them, keeping Suigin's scripts in their
//! `autoexec` folders and reading what those scripts write.
//!
//! Nothing outside an approved root is written or read, and no link inside one
//! is followed. The folder layouts are those the original tool looked for; the
//! roots for Wave and Potassium are inferred from their names.

use std::ffi::OsStr;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::SystemTime;

use ram_core::scripts::{HostKind, RemoteLoader, ScriptHost, ScriptSettings, SyncedFile};

use crate::win;

const HEARTBEAT: &str = include_str!("lua/heartbeat.lua");
const STATS: &str = include_str!("lua/stats.lua");
/// The only files Suigin writes or removes in a host's folders.
const NAMES: [&str; 4] = [
    "suigin-heartbeat.lua",
    "suigin-stats.lua",
    "suigin-tracker.lua",
    "suigin-game-change.lua",
];
/// Scripts a remote command wrote start with this, so that only they can be
/// replaced or removed by one.
const REMOTE: &str = "suigin-remote-";
/// Suigin's files for one account and one script start with this.
const ACCOUNT: &str = "suigin-account-";
const BOM: &[u8] = b"\xEF\xBB\xBF";
const REPARSE_POINT: u32 = 0x400;
/// How far below a root folders are looked for, and how many are looked at.
const DEPTH: usize = 3;
const ENTRIES: usize = 4000;
/// The most that is read of a heartbeat or stats file.
pub const MOST_BYTES: u64 = 64 * 1024;

/// The hosts whose usual folder is there, under `%LOCALAPPDATA%`.
pub fn installed(local: &Path) -> Vec<(HostKind, PathBuf)> {
    [
        (HostKind::Volt, "Volt"),
        (HostKind::Seliware, "Seliware"),
        (HostKind::Wave, "Wave"),
        (HostKind::Potassium, "Potassium"),
    ]
    .into_iter()
    .map(|(kind, name)| (kind, local.join(name)))
    .filter(|(_, root)| root.is_dir())
    .collect()
}

/// The program the original tool knew for a host. Wave and Potassium have none.
pub fn program(kind: HostKind, root: &Path) -> Option<PathBuf> {
    let name = match kind {
        HostKind::Volt => "tauri-app.exe",
        HostKind::Seliware => "app.exe",
        HostKind::Wave | HostKind::Potassium | HostKind::Custom => return None,
    };
    Some(root.join(name)).filter(|exe| exe.is_file())
}

/// A full path on a disk of this PC: no share, no mapped drive.
pub fn is_local(path: &Path) -> bool {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| matches!(part, Component::Normal(_)))
        && !win::is_network_drive(letter)
}

fn is_link(found: &Metadata) -> bool {
    found.file_attributes() & REPARSE_POINT != 0
}

/// Whether `path` is `root` or below it with no link on the way.
pub fn inside(root: &Path, path: &Path) -> bool {
    let plain = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| !is_link(&m));
    let Ok(below) = path.strip_prefix(root) else {
        return false;
    };
    let mut at = root.to_owned();
    is_local(root)
        && plain(&at)
        && below.components().all(|part| {
            at.push(part);
            matches!(part, Component::Normal(_)) && plain(&at)
        })
        // A link above the root may still lead to a share.
        && fs::canonicalize(path).is_ok_and(|real| is_local(&real))
}

/// The script folders below `root`, and the program to show with them.
pub fn discover(
    kind: HostKind,
    root: &Path,
    exe: Option<&Path>,
) -> Result<ScriptHost, &'static str> {
    if !is_local(root) {
        return Err("Give a full path on a disk of this PC, not a network folder.");
    }
    if root.parent().is_none() {
        return Err("A whole drive is too much. Give the host\u{2019}s own folder.");
    }
    if !root.is_dir() || !inside(root, root) {
        return Err("That folder is not there, or is a link.");
    }
    let is_program = |exe: &Path| {
        let named = exe.extension().and_then(OsStr::to_str);
        is_local(exe) && exe.is_file() && named.is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    };
    if exe.is_some_and(|exe| !is_program(exe)) {
        return Err("The program must be an .exe file on this PC.");
    }
    let mut autoexec = Vec::new();
    let mut workspaces = Vec::new();
    // Level by level, so that the folders nearest the root are found first.
    let mut folders = vec![(root.to_owned(), 0)];
    let mut looked = 0;
    let mut next = 0;
    while let Some((folder, depth)) = folders.get(next).cloned() {
        next += 1;
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten().take(ENTRIES.saturating_sub(looked)) {
            looked += 1;
            // Of the entry itself: a link is not followed.
            let Ok(found) = entry.metadata() else {
                continue;
            };
            if !found.is_dir() || is_link(&found) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let seliware = kind == HostKind::Seliware;
            match name.as_str() {
                "autoexec" | "autoexecute" => autoexec.push(entry.path()),
                "seliware-autoexec" if seliware => autoexec.push(entry.path()),
                "workspace" | "workspaces" => workspaces.push((depth, entry.path())),
                "seliware-workspace" if seliware => workspaces.push((depth, entry.path())),
                _ if depth + 1 < DEPTH => folders.push((entry.path(), depth + 1)),
                _ => {}
            }
        }
    }
    if autoexec.is_empty() {
        return Err("No autoexec or autoexecute folder was found in that folder.");
    }
    autoexec.sort();
    workspaces.sort();
    Ok(ScriptHost {
        kind,
        root: root.to_owned(),
        autoexec,
        workspace: workspaces.into_iter().next().map(|(_, path)| path),
        exe: exe.map(Path::to_owned),
    })
}

/// An `https` address that can be put between quotes in a script.
pub fn usable_url(url: &str) -> bool {
    url.len() <= 2048
        && url
            .strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty())
        && url
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '\\'))
}

fn loader(remote: &RemoteLoader, before: &str) -> Option<Result<String, &'static str>> {
    let url = remote.active()?;
    Some(if usable_url(url) {
        Ok(format!(
            "-- Written by Suigin. Runs unpinned code from this address.\n\
             {before}loadstring(game:HttpGet(\"{url}\"))()\n"
        ))
    } else {
        Err("The address must be a plain https:// address.")
    })
}

/// What each file should hold; `None` when it should not be there.
fn wanted(settings: &ScriptSettings) -> [Option<Result<String, &'static str>>; 4] {
    let id: String = settings
        .tracker_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let identity = if id.is_empty() {
        String::new()
    } else {
        format!("_G.Config = {{ UserID = \"{id}\", discord_id = \"\", Note = \"\" }}\n")
    };
    [
        settings.heartbeat.then(|| Ok(HEARTBEAT.to_owned())),
        settings.stats.then(|| Ok(STATS.to_owned())),
        loader(&settings.tracker, &identity),
        loader(&settings.game_change, ""),
    ]
}

fn said(error: &io::Error) -> String {
    format!("Windows refused: {}.", error.kind())
}

/// Writes beside the target and renames over it. Unchanged files are left.
fn put(path: &Path, text: &str) -> io::Result<()> {
    let old = match fs::symlink_metadata(path) {
        Ok(found) if is_link(&found) || !found.is_file() => {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(_) => Some(fs::read(path)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    // A file that has a byte order mark keeps it.
    let mark = old.as_ref().is_some_and(|old| old.starts_with(BOM));
    let mut bytes = if mark { BOM.to_vec() } else { Vec::new() };
    bytes.extend_from_slice(text.as_bytes());
    if old.as_ref() == Some(&bytes) {
        return Ok(());
    }
    let temp = path.with_extension("suigin-tmp");
    // Removes a leftover, or a link itself rather than what it leads to.
    let _ = fs::remove_file(&temp);
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut file| {
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Writes, or with `text` as `None` removes, one script a remote command named.
/// `name` is letters, digits, `-` and `_` only.
pub fn remote_script(
    root: &Path,
    folder: &Path,
    name: &str,
    text: Option<&str>,
) -> Result<(), &'static str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    if name.is_empty() || name.len() > 64 || !name.chars().all(plain) {
        return Err("A script name is up to 64 letters, digits, - and _.");
    }
    if text.is_some_and(|text| text.len() as u64 > MOST_BYTES) {
        return Err("The script is too large.");
    }
    if !inside(root, folder) {
        return Err("The script folder is gone, or a link leads out of it.");
    }
    let path = folder.join(format!("{REMOTE}{name}.lua"));
    match text {
        Some(text) => put(&path, text),
        None => remove(&path),
    }
    .map_err(|_| "Windows refused to change the script.")
}

/// Removes every script remote commands left in `folder`.
fn remove_remote(folder: &Path) -> Vec<SyncedFile> {
    let Ok(found) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let ours = |name: &str| name.starts_with(REMOTE) && name.ends_with(".lua");
    found
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(ours))
        .filter_map(|entry| {
            let path = entry.path();
            let problem = Some(said(&remove(&path).err()?));
            Some(SyncedFile { path, problem })
        })
        .collect()
}

/// Removes what remote commands wrote in one approved folder, and returns what
/// is still there. A folder that is gone holds nothing.
pub fn clear_remote(root: &Path, folder: &Path) -> Vec<SyncedFile> {
    if matches!(folder.try_exists(), Ok(false)) {
        return Vec::new();
    }
    if !inside(root, folder) {
        return vec![SyncedFile {
            path: folder.to_owned(),
            problem: Some("It is gone, or a link now leads out of the approved folder.".to_owned()),
        }];
    }
    remove_remote(folder)
}

/// Whether `name` is one of the files Suigin writes for one account and one
/// script, and nothing else: no folder part, no other extension.
fn is_account_file(name: &str) -> bool {
    name.starts_with(ACCOUNT)
        && name.ends_with(".lua")
        && name.len() > ACCOUNT.len() + ".lua".len()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Brings the per-account scripts in one approved folder in line with
/// `wanted`, each a file name and its text. Files Suigin wrote there for an
/// account or script that is no longer assigned are removed. Nothing else in
/// the folder is touched.
pub fn sync_accounts(root: &Path, folder: &Path, wanted: &[(String, String)]) -> Vec<SyncedFile> {
    if matches!(folder.try_exists(), Ok(false)) {
        return Vec::new();
    }
    if !inside(root, folder) {
        return vec![SyncedFile {
            path: folder.to_owned(),
            problem: Some("It is gone, or a link now leads out of the approved folder.".to_owned()),
        }];
    }
    let mut files = Vec::new();
    for (name, text) in wanted {
        if !is_account_file(name) {
            continue;
        }
        let path = folder.join(name);
        let problem = put(&path, text).err().map(|e| said(&e));
        files.push(SyncedFile { path, problem });
    }
    files.extend(remove_account_files(folder, |name| {
        wanted.iter().any(|(wanted, _)| wanted == name)
    }));
    files
}

/// Removes the per-account files in `folder` that `keep` does not name.
fn remove_account_files(folder: &Path, keep: impl Fn(&str) -> bool) -> Vec<SyncedFile> {
    let mut files = Vec::new();
    let Ok(found) = fs::read_dir(folder) else {
        return files;
    };
    for entry in found.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !is_account_file(&name) || keep(&name) {
            continue;
        }
        let path = entry.path();
        if let Err(error) = remove(&path) {
            files.push(SyncedFile {
                path,
                problem: Some(said(&error)),
            });
        }
    }
    files
}

/// Brings Suigin's scripts in one approved folder in line with the settings.
/// With `settings` as `None`, all of them are removed.
pub fn sync(root: &Path, folder: &Path, settings: Option<&ScriptSettings>) -> Vec<SyncedFile> {
    if !inside(root, folder) {
        return vec![SyncedFile {
            path: folder.to_owned(),
            problem: Some("It is gone, or a link now leads out of the approved folder.".to_owned()),
        }];
    }
    let mut files = match settings {
        Some(_) => Vec::new(),
        None => {
            let mut files = remove_remote(folder);
            files.extend(remove_account_files(folder, |_| false));
            files
        }
    };
    let wanted = settings.map(wanted).unwrap_or_default();
    for (name, wanted) in NAMES.into_iter().zip(wanted) {
        let path = folder.join(name);
        let (kept, problem) = match wanted {
            Some(Ok(text)) => (true, put(&path, &text).err().map(|e| said(&e))),
            Some(Err(why)) => (true, Some(why.to_owned())),
            None => (false, remove(&path).err().map(|e| said(&e))),
        };
        if kept || problem.is_some() {
            files.push(SyncedFile { path, problem });
        }
    }
    files
}

/// Only what Roblox allows in a username, so that it is safe as a file name.
fn is_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// What a script wrote for `username`: when, and the bytes. `None` when there
/// is no file.
pub fn read(
    root: &Path,
    workspace: &Path,
    username: &str,
    suffix: &str,
) -> Option<Result<(SystemTime, Vec<u8>), &'static str>> {
    if !is_username(username) {
        return None;
    }
    let path = workspace.join(format!("{username}{suffix}"));
    fs::symlink_metadata(&path).ok()?;
    if !inside(root, &path) {
        return Some(Err("The file is a link."));
    }
    let read = File::open(&path).and_then(|file| {
        let written = file.metadata()?.modified()?;
        let mut bytes = Vec::new();
        file.take(MOST_BYTES + 1).read_to_end(&mut bytes)?;
        Ok((written, bytes))
    });
    Some(match read {
        Ok((_, bytes)) if bytes.len() as u64 > MOST_BYTES => Err("The file is too large."),
        Ok(found) => Ok(found),
        Err(_) => Err("The file could not be read."),
    })
}

#[cfg(test)]
#[path = "remote_script_tests.rs"]
mod remote_tests;
#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
