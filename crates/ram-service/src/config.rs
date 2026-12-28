//! What the service was installed to start, and the check on it.

use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};

use serde::{Deserialize, Serialize};

use crate::APP;

/// Written at install under Program Files, where only administrators write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// The canonical path of the app.
    pub app: PathBuf,
    /// The SID of the only user the app is started for.
    pub owner: String,
}

const REPARSE_POINT: u32 = 0x400;

fn local(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    )
}

/// `path` without the `\\?\` that canonicalising adds.
fn plain(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(text) if !text.starts_with("UNC\\") => PathBuf::from(text),
        _ => path,
    }
}

/// The path to keep for the app in `folder`.
pub fn app_in(folder: &Path) -> Result<PathBuf, &'static str> {
    let app = folder.join(APP);
    let real = fs::canonicalize(&app).map_err(|_| "suigin-app.exe is not beside this program.")?;
    let real = plain(real);
    check(&real)?;
    Ok(real)
}

/// Refuses every path but a plain local file called `suigin-app.exe` that is
/// still where it was, with no link in the way.
pub fn check(app: &Path) -> Result<(), &'static str> {
    if !app.is_absolute() || !local(app) {
        return Err("The app must be on a local drive.");
    }
    if app
        .file_name()
        .is_none_or(|name| !name.eq_ignore_ascii_case(APP))
    {
        return Err("Only suigin-app.exe is ever started.");
    }
    let found = fs::symlink_metadata(app).map_err(|_| "The app is not where it was.")?;
    if !found.is_file() || found.file_attributes() & REPARSE_POINT != 0 {
        return Err("The app is a link or not a file.");
    }
    let real = fs::canonicalize(app).map_err(|_| "The app is not where it was.")?;
    let same = plain(real)
        .as_os_str()
        .eq_ignore_ascii_case(app.as_os_str());
    if !same {
        return Err("A link now leads to the app.");
    }
    Ok(())
}

pub fn read(file: &Path) -> io::Result<Config> {
    Ok(serde_json::from_slice(&fs::read(file)?)?)
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
