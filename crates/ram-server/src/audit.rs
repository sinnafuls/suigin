//! The record of every attempt to read a cookie, one JSON object per line.

use std::fs::{self, File};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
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

// shortcut: the file is never rotated; upgrade when it passes 10 MB in use.
pub(crate) struct Audit {
    file: Mutex<File>,
}

impl Audit {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let file = File::options().append(true).create(true).open(path)?;
        Ok(Self {
            file: Mutex::new(file),
        })
    }

    /// A small append, so it is done in place.
    pub fn record(&self, entry: &Entry) -> io::Result<()> {
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.write_all(&line)?;
        file.flush()
    }
}
