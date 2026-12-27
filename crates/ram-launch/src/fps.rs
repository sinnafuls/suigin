//! The frame-rate cap: `FramerateCap` in `GlobalBasicSettings_13.xml`.
//!
//! All clients share the file, so the user's value is changed for one launch
//! and put back. A journal in our own folder records that value until then. It
//! is held open while the change is live, so a journal nobody holds was left by
//! a crash.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::files::write_atomic;

const NAME: &[u8] = b"name=\"FramerateCap\"";
const LONGEST_VALUE: usize = 64;
/// `previous=`, a value and the newline.
const LONGEST_JOURNAL: u64 = LONGEST_VALUE as u64 + 10;

#[derive(Clone)]
pub(crate) struct Paths {
    pub settings: PathBuf,
    pub journal: PathBuf,
}

impl Paths {
    pub(crate) fn under(local_app_data: &Path) -> Self {
        Self {
            settings: local_app_data.join(r"Roblox\GlobalBasicSettings_13.xml"),
            journal: local_app_data.join(r"suigin\fps-restore"),
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// Where the number is, when the element is there.
fn value_range(xml: &[u8]) -> Option<Range<usize>> {
    let name = find(xml, NAME)?;
    let start = name + find(&xml[name..], b">")? + 1;
    let end = start + find(&xml[start..], b"</int>")?;
    Some(start..end)
}

fn element(value: &str) -> String {
    format!("<int name=\"FramerateCap\">{value}</int>")
}

/// What may be spliced into the settings file as the cap.
fn is_number(text: &str) -> bool {
    text.len() <= LONGEST_VALUE && text.trim().parse::<i64>().is_ok() && !text.contains('\n')
}

/// Sets the cap and returns the new file with the previous value, `None` when
/// there was no element. Every other byte stays.
fn with_cap(xml: &[u8], value: &str) -> io::Result<(Vec<u8>, Option<String>)> {
    let mut out = xml.to_vec();
    if let Some(range) = value_range(xml) {
        let previous = std::str::from_utf8(&xml[range.clone()])
            .ok()
            .filter(|text| is_number(text))
            .ok_or_else(|| invalid("FramerateCap is not a number"))?;
        out.splice(range, value.bytes());
        return Ok((out, Some(previous.to_owned())));
    }
    let class = find(xml, b"class=\"UserGameSettings\"")
        .ok_or_else(|| invalid("the settings file has no UserGameSettings"))?;
    let at = class
        + find(&xml[class..], b"</Properties>")
            .ok_or_else(|| invalid("the settings file has no UserGameSettings properties"))?;
    out.splice(at..at, element(value).bytes());
    Ok((out, None))
}

fn put_back(settings: &Path, previous: Option<&str>) -> io::Result<()> {
    let xml = match std::fs::read(settings) {
        Ok(xml) => xml,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let Some(range) = value_range(&xml) else {
        return Ok(());
    };
    let mut out = xml.clone();
    match previous {
        Some(previous) => {
            out.splice(range, previous.bytes());
        }
        None => {
            let added = element(std::str::from_utf8(&xml[range]).unwrap_or_default());
            if let Some(at) = find(&xml, added.as_bytes()) {
                out.drain(at..at + added.len());
            }
        }
    }
    write_atomic(settings, &out)
}

/// A live change. Dropping it restores the user's value.
pub(crate) struct AppliedCap {
    paths: Paths,
    previous: Option<String>,
    journal: Option<File>,
}

impl AppliedCap {
    pub(crate) fn apply(paths: &Paths, cap: u16) -> io::Result<Self> {
        recover(paths)?;
        let xml = std::fs::read(&paths.settings)?;
        let (changed, previous) = with_cap(&xml, &cap.to_string())?;
        if let Some(folder) = paths.journal.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Fails while another process of ours has a change live.
        let mut journal = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .open(&paths.journal)?;
        let line = match &previous {
            Some(value) => format!("previous={value}\n"),
            None => "absent\n".to_owned(),
        };
        journal.write_all(line.as_bytes())?;
        journal.sync_all()?;
        let applied = Self {
            paths: paths.clone(),
            previous,
            journal: Some(journal),
        };
        write_atomic(&paths.settings, &changed)?;
        Ok(applied)
    }
}

impl Drop for AppliedCap {
    fn drop(&mut self) {
        let Some(journal) = self.journal.take() else {
            return;
        };
        let restored = put_back(&self.paths.settings, self.previous.as_deref());
        drop(journal);
        // The journal stays after a failure, for the next launch or start.
        match restored.and_then(|()| std::fs::remove_file(&self.paths.journal)) {
            Ok(()) => {}
            Err(error) => tracing::warn!(%error, "the frame-rate cap was not restored"),
        }
    }
}

/// Undoes a change left by a crash. Does nothing while its owner is alive.
pub(crate) fn recover(paths: &Paths) -> io::Result<()> {
    const SHARING_VIOLATION: i32 = 32;
    let mut journal = match OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ)
        .open(&paths.journal)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    Read::by_ref(&mut journal)
        .take(LONGEST_JOURNAL + 1)
        .read_to_end(&mut bytes)?;
    let line = std::str::from_utf8(&bytes)
        .ok()
        .filter(|_| bytes.len() as u64 <= LONGEST_JOURNAL);
    // A line without its newline was cut off before the settings were touched.
    // Anything else that `apply` did not write is dropped the same way.
    match line.and_then(|line| line.strip_suffix('\n')) {
        Some("absent") => put_back(&paths.settings, None)?,
        Some(line) => match line.strip_prefix("previous=") {
            Some(previous) if is_number(previous) => put_back(&paths.settings, Some(previous))?,
            _ => tracing::warn!("an unreadable frame-rate journal was dropped"),
        },
        None => {}
    }
    drop(journal);
    std::fs::remove_file(&paths.journal)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testing::FakeEnv;

    pub(crate) const XML: &str = "<roblox version=\"4\">\r\n\t<Item class=\"UserGameSettings\">\r\n\t\t<Properties>\r\n\t\t\t<int name=\"FramerateCap\">-1</int>\r\n\t\t\t<int name=\"Other\">60</int>\r\n\t\t</Properties>\r\n\t</Item>\r\n</roblox>";

    fn setup(xml: &str) -> (FakeEnv, Paths) {
        let env = FakeEnv::new();
        let paths = Paths::under(env.path());
        env.write_settings(xml);
        (env, paths)
    }

    fn read(paths: &Paths) -> String {
        std::fs::read_to_string(&paths.settings).unwrap()
    }

    #[test]
    fn only_the_number_changes_and_comes_back() {
        let (_env, paths) = setup(XML);
        let applied = AppliedCap::apply(&paths, 30).unwrap();
        assert_eq!(read(&paths), XML.replace(">-1<", ">30<"));
        drop(applied);
        assert_eq!(read(&paths), XML);
        assert!(!paths.journal.exists());
    }

    #[test]
    fn a_missing_element_is_added_and_removed() {
        let without = XML.replace("<int name=\"FramerateCap\">-1</int>", "");
        let (_env, paths) = setup(&without);
        let applied = AppliedCap::apply(&paths, 30).unwrap();
        assert!(read(&paths).contains("<int name=\"FramerateCap\">30</int></Properties>"));
        drop(applied);
        assert_eq!(read(&paths), without);
    }

    #[test]
    fn a_crash_is_recovered_but_a_live_change_is_left_alone() {
        let (_env, paths) = setup(XML);
        let mut applied = AppliedCap::apply(&paths, 30).unwrap();
        recover(&paths).unwrap();
        assert!(read(&paths).contains(">30<"));
        assert!(AppliedCap::apply(&paths, 60).is_err());

        // The process dies: the handle closes and nothing is restored.
        applied.journal = None;
        drop(applied);
        assert!(read(&paths).contains(">30<"));
        recover(&paths).unwrap();
        assert_eq!(read(&paths), XML);
        assert!(!paths.journal.exists());
    }

    #[test]
    fn a_half_written_journal_changes_nothing() {
        let (_env, paths) = setup(XML);
        std::fs::create_dir_all(paths.journal.parent().unwrap()).unwrap();
        std::fs::write(&paths.journal, "previous=2").unwrap();
        recover(&paths).unwrap();
        assert_eq!(read(&paths), XML);
        assert!(!paths.journal.exists());
    }

    #[test]
    fn a_tampered_journal_is_dropped_and_never_reaches_the_settings() {
        let (_env, paths) = setup(XML);
        std::fs::create_dir_all(paths.journal.parent().unwrap()).unwrap();
        let long = format!("previous={}1\n", " ".repeat(100));
        for journal in [
            &b"previous=1</int><string name=\"x\">y</string><int>\n"[..],
            b"previous=1\n2\n",
            b"previous=\n",
            b"previous=\xff\n",
            long.as_bytes(),
        ] {
            std::fs::write(&paths.journal, journal).unwrap();
            recover(&paths).unwrap();
            assert_eq!(read(&paths), XML);
            assert!(!paths.journal.exists());
        }
    }

    #[test]
    fn unusable_files_are_refused_untouched() {
        for xml in ["<roblox></roblox>", &XML.replace(">-1<", ">x<")] {
            let (_env, paths) = setup(xml);
            assert!(AppliedCap::apply(&paths, 30).is_err());
            assert_eq!(read(&paths), xml);
            assert!(!paths.journal.exists());
        }
    }
}
