//! The record of every attempt to read a cookie, one JSON object per line.

use std::fs::{self, File};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ram_core::AccountId;
use serde::Serialize;
use time::OffsetDateTime;

#[derive(Serialize)]
pub(crate) struct Entry {
    #[serde(with = "time::serde::rfc3339")]
    pub time: OffsetDateTime,
    /// `None` when the request named no account that could be identified.
    pub account: Option<AccountId>,
    pub client: SocketAddr,
    pub outcome: &'static str,
    /// The error code of a refusal.
    pub reason: Option<&'static str>,
}

/// Refused requests are recorded too, so any local program can add lines. At
/// this size the file becomes `.old`, replacing the one before it.
const LARGEST: u64 = 5 * 1024 * 1024;

pub(crate) struct Audit {
    path: PathBuf,
    file: Mutex<File>,
}

fn append_to(path: &Path) -> io::Result<File> {
    File::options().append(true).create(true).open(path)
}

impl Audit {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let file = Mutex::new(append_to(&path)?);
        Ok(Self { path, file })
    }

    /// A small append, so it is done in place.
    pub fn record(&self, entry: &Entry) -> io::Result<()> {
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if file.metadata()?.len() >= LARGEST {
            fs::rename(&self.path, self.path.with_extension("old"))?;
            *file = append_to(&self.path)?;
        }
        file.write_all(&line)?;
        file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_is_set_aside_and_the_new_entry_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("audit.log");
        File::create(&path).unwrap().set_len(LARGEST).unwrap();
        let audit = Audit::open(path.clone()).unwrap();
        let entry = Entry {
            time: OffsetDateTime::UNIX_EPOCH,
            account: None,
            client: ([127, 0, 0, 1], 1).into(),
            outcome: "refused",
            reason: Some("unauthorized"),
        };
        audit.record(&entry).unwrap();
        audit.record(&entry).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        let old = fs::metadata(path.with_extension("old")).unwrap();
        assert_eq!(old.len(), LARGEST);
    }
}
