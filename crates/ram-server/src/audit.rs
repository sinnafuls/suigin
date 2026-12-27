//! The record of every attempt to read a cookie, one JSON object per line.

use std::fs::{self, File};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ram_core::AccountId;
use serde::Serialize;
use time::{Duration, OffsetDateTime};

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

/// At this size old refused lines are thrown out. Only when the other lines
/// still fill half of it does the file become `.old`, replacing the one before.
/// Refused requests need no token, so they must never push out an allowed one.
const LARGEST: u64 = 5 * 1024 * 1024;
/// Refused lines that survive being thrown out.
const KEPT_REFUSED: usize = 100;
/// Refused lines written in one minute. The rest are counted.
const PER_MINUTE: u32 = 10;
const REFUSED: &str = "refused";

pub(crate) struct Audit {
    path: PathBuf,
    log: Mutex<Log>,
}

struct Log {
    file: File,
    /// When the current minute of refused lines began.
    minute: Option<OffsetDateTime>,
    written: u32,
    unwritten: u64,
    /// The newest refused request that was only counted.
    last: Option<(OffsetDateTime, SocketAddr)>,
}

/// Stands for the refused requests that got no line of their own.
#[derive(Serialize)]
struct Counted {
    #[serde(with = "time::serde::rfc3339")]
    time: OffsetDateTime,
    account: Option<AccountId>,
    client: SocketAddr,
    outcome: &'static str,
    reason: &'static str,
    count: u64,
}

fn append_to(path: &Path) -> io::Result<File> {
    File::options().append(true).create(true).open(path)
}

impl Audit {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let log = Mutex::new(Log {
            file: append_to(&path)?,
            minute: None,
            written: 0,
            unwritten: 0,
            last: None,
        });
        Ok(Self { path, log })
    }

    /// A small append, so it is done in place.
    pub fn record(&self, entry: &Entry) -> io::Result<()> {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        // Either way round: requests can arrive here slightly out of order, and
        // the clock can be set back.
        let over = log
            .minute
            .is_none_or(|start| (entry.time - start).abs() >= Duration::MINUTE);
        if over {
            self.write_count(&mut log)?;
            log.minute = Some(entry.time);
            log.written = 0;
        }
        if entry.outcome == REFUSED {
            if log.written >= PER_MINUTE {
                log.unwritten += 1;
                log.last = Some((entry.time, entry.client));
                return Ok(());
            }
            log.written += 1;
        }
        self.append(&mut log, entry)
    }

    fn write_count(&self, log: &mut Log) -> io::Result<()> {
        let Some((time, client)) = log.last else {
            return Ok(());
        };
        let line = Counted {
            time,
            account: None,
            client,
            outcome: REFUSED,
            reason: "more_refused",
            count: log.unwritten,
        };
        self.append(log, &line)?;
        log.unwritten = 0;
        log.last = None;
        Ok(())
    }

    fn append(&self, log: &mut Log, line: &impl Serialize) -> io::Result<()> {
        let mut line = serde_json::to_vec(line)?;
        line.push(b'\n');
        if log.file.metadata()?.len() >= LARGEST {
            self.make_room(log)?;
        }
        log.file.write_all(&line)?;
        log.file.flush()
    }

    fn make_room(&self, log: &mut Log) -> io::Result<()> {
        let text = fs::read(&self.path)?;
        let mark = format!("\"outcome\":\"{REFUSED}\"");
        let refused = |line: &[u8]| line.windows(mark.len()).any(|part| part == mark.as_bytes());
        let lines = || text.split_inclusive(|&byte| byte == b'\n');
        let mut spare = lines()
            .filter(|line| refused(line))
            .count()
            .saturating_sub(KEPT_REFUSED);
        let kept: Vec<u8> = lines()
            .filter(|line| {
                let drop = spare > 0 && refused(line);
                spare -= usize::from(drop);
                !drop
            })
            .flatten()
            .copied()
            .collect();
        if kept.len() as u64 >= LARGEST / 2 {
            fs::rename(&self.path, self.path.with_extension("old"))?;
        } else {
            // Written aside and renamed over, so that a crash loses nothing.
            let aside = self.path.with_extension("tmp");
            let mut file = File::create(&aside)?;
            file.write_all(&kept)?;
            file.sync_all()?;
            fs::rename(&aside, &self.path)?;
        }
        log.file = append_to(&self.path)?;
        Ok(())
    }
}

/// The server is stopping: a count still in memory is written now.
impl Drop for Audit {
    fn drop(&mut self) {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = self.write_count(&mut log) {
            tracing::warn!(%error, "the API audit log could not be completed");
        }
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

    fn entry(outcome: &'static str, seconds: i64) -> Entry {
        Entry {
            time: OffsetDateTime::UNIX_EPOCH + Duration::seconds(seconds),
            account: None,
            client: ([127, 0, 0, 1], 1).into(),
            outcome,
            reason: (outcome == REFUSED).then_some("unauthorized"),
        }
    }

    fn lines(path: &Path) -> Vec<serde_json::Value> {
        let text = fs::read_to_string(path).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn refused_lines_are_limited_each_minute_and_the_rest_counted() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("audit.log");
        let audit = Audit::open(path.clone()).unwrap();
        for _ in 0..25 {
            audit.record(&entry(REFUSED, 0)).unwrap();
        }
        // Taken just before the first one, and recorded after it.
        audit.record(&entry(REFUSED, -1)).unwrap();
        audit.record(&entry("allowed", 59)).unwrap();
        assert_eq!(lines(&path).len(), 11);
        audit.record(&entry(REFUSED, 60)).unwrap();
        let all = lines(&path);
        assert_eq!(all.len(), 13);
        assert_eq!(all[10]["outcome"], "allowed");
        assert_eq!(all[11]["reason"], "more_refused");
        assert_eq!(all[11]["count"], 16);

        for _ in 0..12 {
            audit.record(&entry(REFUSED, 61)).unwrap();
        }
        drop(audit);
        assert_eq!(lines(&path).last().unwrap()["count"], 3);
    }

    #[test]
    fn refused_requests_never_push_out_an_allowed_one() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("audit.log");
        let audit = Audit::open(path.clone()).unwrap();
        audit.record(&entry("allowed", 0)).unwrap();
        let refused = serde_json::to_string(&entry(REFUSED, 0)).unwrap() + "\n";
        let full = refused.repeat(LARGEST as usize / refused.len() + 1);
        // Twice over, which used to push the first line out of both files.
        for minute in 1..=2 {
            let mut file = append_to(&path).unwrap();
            file.write_all(full.as_bytes()).unwrap();
            audit.record(&entry(REFUSED, minute * 60)).unwrap();
            let all = lines(&path);
            assert_eq!(all[0]["outcome"], "allowed");
            assert_eq!(all.len(), 1 + KEPT_REFUSED + 1);
        }
        assert!(!path.with_extension("old").exists());
    }
}
