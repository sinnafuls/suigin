//! Updating an installed copy: run the new installer.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

use crate::UpdateError;
use crate::manifest::digest;

const FOLDER: &str = "suigin-update-";
const SETUP: &str = "setup.exe";
/// Others may read the file, but not write, rename or delete it.
const FILE_SHARE_READ: u32 = 1;

pub(crate) fn start(bytes: &[u8], exe: &Path, downloads: &Path) -> Result<(), UpdateError> {
    start_with(bytes, exe, downloads, |setup, arguments| {
        Command::new(setup).args(arguments).spawn().map(drop)
    })
}

pub(crate) fn start_with(
    bytes: &[u8],
    exe: &Path,
    downloads: &Path,
    run: impl FnOnce(&Path, &[OsString]) -> io::Result<()>,
) -> Result<(), UpdateError> {
    let app = exe
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    // New and empty, so no planted library sits beside the installer.
    let folder = tempfile::Builder::new()
        .prefix(FOLDER)
        .tempdir_in(downloads)?;
    let setup = folder.path().join(SETUP);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&setup)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    let held = hold_verified(&setup, bytes)?;
    let mut directory = OsString::from("/DIR=");
    directory.push(app);
    let arguments = [
        "/SILENT".into(),
        "/SUPPRESSMSGBOXES".into(),
        "/NORESTART".into(),
        "/CLOSEAPPLICATIONS".into(),
        "/RELAUNCH=1".into(),
        directory,
    ];
    run(&setup, &arguments)?;
    drop(held);
    // The installer still needs its file; `recover` removes it next time.
    let _ = folder.keep();
    Ok(())
}

/// Opens `path` so that it cannot change while the handle lives, then makes
/// sure it still holds the verified bytes. A process started from it while the
/// handle is held runs exactly those bytes.
pub(crate) fn hold_verified(path: &Path, verified: &[u8]) -> Result<File, UpdateError> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let mut on_disk = Vec::with_capacity(verified.len());
    (&mut file)
        .take(verified.len() as u64 + 1)
        .read_to_end(&mut on_disk)?;
    if on_disk.len() != verified.len() || digest(&on_disk) != digest(verified) {
        return Err(UpdateError::Mismatch("the file changed on disk"));
    }
    Ok(file)
}

/// Removes only what [`start`] makes. A running installer cannot be deleted and
/// is left for later.
pub(crate) fn remove_old_downloads(downloads: &Path) {
    let Ok(entries) = fs::read_dir(downloads) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(FOLDER))
        {
            let _ = fs::remove_file(entry.path().join(SETUP));
            let _ = fs::remove_dir(entry.path());
        }
    }
}
