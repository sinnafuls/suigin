//! The frame-rate cap: `FramerateCap` in `GlobalBasicSettings_13.xml`.
//!
//! All clients share the file, so the user's value is changed for one launch
//! and put back. Roblox writes the file again when it closes, so a client that
//! ran with a cap can write it back later. A journal in our own folder records
//! the user's value and the caps written until no client runs. It is held open
//! while a launch reads the file.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::ops::Range;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::files::write_atomic;

const NAME: &[u8] = b"name=\"FramerateCap\"";
const LONGEST_VALUE: usize = 64;
const LONGEST_JOURNAL: u64 = 4096;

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

/// The user's value and every cap written since it was theirs.
#[derive(Default)]
struct Journal {
    /// `None` when there was no element.
    previous: Option<String>,
    /// Empty in a journal of an earlier version, which is restored whatever
    /// the file says.
    caps: Vec<u16>,
}

impl Journal {
    fn text(&self) -> String {
        let mut text = match &self.previous {
            Some(value) => format!("previous={value}\n"),
            None => "absent\n".to_owned(),
        };
        for cap in &self.caps {
            text.push_str(&format!("cap={cap}\n"));
        }
        text
    }

    fn parse(text: &str) -> Option<Self> {
        // A line without its newline was cut off before the settings were
        // touched.
        let mut lines = text.strip_suffix('\n')?.split('\n');
        let previous = match lines.next()? {
            "absent" => None,
            line => Some(line.strip_prefix("previous=").filter(|v| is_number(v))?),
        };
        let caps = lines
            .map(|line| line.strip_prefix("cap=")?.parse().ok())
            .collect::<Option<_>>()?;
        Some(Self {
            previous: previous.map(str::to_owned),
            caps,
        })
    }

    /// Whether `value` is one we wrote rather than the user's.
    fn wrote(&self, value: &str) -> bool {
        value
            .trim()
            .parse()
            .is_ok_and(|value: u16| self.caps.contains(&value))
    }
}

/// Puts the user's value back, unless the file holds one that is not ours.
fn put_back(settings: &Path, journal: &Journal) -> io::Result<()> {
    let xml = match std::fs::read(settings) {
        Ok(xml) => xml,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let Some(range) = value_range(&xml) else {
        return Ok(());
    };
    let current = std::str::from_utf8(&xml[range.clone()]).unwrap_or_default();
    if !journal.caps.is_empty() && !journal.wrote(current) {
        return Ok(());
    }
    let mut out = xml.clone();
    match &journal.previous {
        Some(previous) => {
            out.splice(range, previous.bytes());
        }
        None => {
            let added = element(current);
            if let Some(at) = find(&xml, added.as_bytes()) {
                out.drain(at..at + added.len());
            }
        }
    }
    if out == xml {
        return Ok(());
    }
    write_atomic(settings, &out)
}

fn current_value(settings: &Path) -> io::Result<Option<String>> {
    let xml = match std::fs::read(settings) {
        Ok(xml) => xml,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(value_range(&xml)
        .and_then(|range| std::str::from_utf8(&xml[range]).ok())
        .filter(|value| is_number(value))
        .map(str::to_owned))
}

enum Found {
    Nothing,
    /// A launch of ours is reading the file.
    Live,
    Left(Journal),
}

/// Drops a journal that `apply` did not write.
fn read_journal(paths: &Paths) -> io::Result<Found> {
    const SHARING_VIOLATION: i32 = 32;
    let mut file = match OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ)
        .open(&paths.journal)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
        Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => return Ok(Found::Live),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(LONGEST_JOURNAL + 1)
        .read_to_end(&mut bytes)?;
    drop(file);
    let text = std::str::from_utf8(&bytes)
        .ok()
        .filter(|_| bytes.len() as u64 <= LONGEST_JOURNAL);
    if let Some(journal) = text.and_then(Journal::parse) {
        return Ok(Found::Left(journal));
    }
    if text.is_none_or(|text| text.ends_with('\n')) {
        tracing::warn!("an unreadable frame-rate journal was dropped");
    }
    std::fs::remove_file(&paths.journal)?;
    Ok(Found::Nothing)
}

/// A live change. Dropping it restores the user's value and leaves the journal
/// for [`finish`].
pub(crate) struct AppliedCap {
    paths: Paths,
    journal: Journal,
    held: Option<File>,
}

impl AppliedCap {
    pub(crate) fn apply(paths: &Paths, cap: u16) -> io::Result<Self> {
        let pending = match read_journal(paths)? {
            Found::Nothing => Journal::default(),
            // Fails while another process of ours has a change live.
            Found::Live => return Err(io::ErrorKind::ResourceBusy.into()),
            Found::Left(journal) => {
                put_back(&paths.settings, &journal)?;
                journal
            }
        };
        let xml = std::fs::read(&paths.settings)?;
        let (changed, previous) = with_cap(&xml, &cap.to_string())?;
        let mut caps = pending.caps;
        if !caps.contains(&cap) {
            caps.push(cap);
        }
        let journal = Journal { previous, caps };
        if let Some(folder) = paths.journal.parent() {
            std::fs::create_dir_all(folder)?;
        }
        write_atomic(&paths.journal, journal.text().as_bytes())?;
        let held = OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ)
            .open(&paths.journal)?;
        let applied = Self {
            paths: paths.clone(),
            journal,
            held: Some(held),
        };
        write_atomic(&paths.settings, &changed)?;
        Ok(applied)
    }
}

impl Drop for AppliedCap {
    fn drop(&mut self) {
        let Some(held) = self.held.take() else {
            return;
        };
        // The journal stays, so a failure is tried again.
        if let Err(error) = put_back(&self.paths.settings, &self.journal) {
            tracing::warn!(%error, "the frame-rate cap was not restored");
        }
        drop(held);
    }
}

/// Restores a cap that a crash left, or that a client wrote back. Does nothing
/// while a launch is reading the file.
pub(crate) fn recover(paths: &Paths) -> io::Result<()> {
    if let Found::Left(mut journal) = read_journal(paths)? {
        // A value we did not write is the user's choice from now on: a later
        // write-back of a cap restores this one.
        if let Some(value) = current_value(&paths.settings)?
            && !journal.caps.is_empty()
            && !journal.wrote(&value)
            && journal.previous.as_deref() != Some(&value)
        {
            journal.previous = Some(value);
            write_atomic(&paths.journal, journal.text().as_bytes())?;
        }
        put_back(&paths.settings, &journal)?;
        // An earlier version's journal names no cap: restored once, as then.
        if journal.caps.is_empty() {
            std::fs::remove_file(&paths.journal)?;
        }
    }
    Ok(())
}

/// As [`recover`], and then forgets the change. For when no client runs, so
/// none is left to write the cap back.
pub(crate) fn finish(paths: &Paths) -> io::Result<()> {
    if let Found::Left(journal) = read_journal(paths)? {
        put_back(&paths.settings, &journal)?;
        std::fs::remove_file(&paths.journal)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "fps_tests.rs"]
mod final_restore_tests;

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
        finish(&paths).unwrap();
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
        applied.held = None;
        drop(applied);
        assert!(read(&paths).contains(">30<"));
        recover(&paths).unwrap();
        assert_eq!(read(&paths), XML);
        finish(&paths).unwrap();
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
