//! The service's log: plain lines, no names, paths or secrets, at most two
//! files.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// At this size the file becomes `.old`, replacing the one before.
const LARGEST: u64 = 1024 * 1024;

/// `words` are fixed sentences of the program, never anything received.
pub fn line(path: &Path, words: &'static str) -> io::Result<()> {
    if fs::metadata(path).is_ok_and(|found| found.len() >= LARGEST) {
        fs::rename(path, path.with_extension("old"))?;
    }
    let at = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(io::Error::other)?;
    let mut file = File::options().append(true).create(true).open(path)?;
    writeln!(file, "{at} {words}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_is_set_aside_once() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("service.log");
        File::create(&path).unwrap().set_len(LARGEST).unwrap();
        line(&path, "started").unwrap();
        line(&path, "stopped").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
        let old = fs::metadata(path.with_extension("old")).unwrap();
        assert_eq!(old.len(), LARGEST);
    }
}
