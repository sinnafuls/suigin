//! Taking accounts out of the two files in which Roblox's client keeps them.
//! Nothing here logs or returns what the files hold.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

use ram_core::privacy::{CleanReport, FileClean};
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::value::RawValue;

use crate::files;

const COOKIES: &str = "RobloxCookies.dat";
const STORAGE: &str = "appStorage.json";
const LARGEST_STORAGE: u64 = 8 * 1024 * 1024;
const DEEPEST: usize = 32;

/// About the account that signed in last.
const ACCOUNT_KEYS: [&str; 13] = [
    "Username",
    "UserId",
    "DisplayName",
    "IsUnder13",
    "Membership",
    "CountryCode",
    "HasRobloxSubscription",
    "AccountBlob",
    "PreviousAccountsList",
    "PlayerHydrationBlob",
    "PlayerHydrationSignature",
    "PolicyServiceHttpResponse",
    "ActivePartyId",
];
/// About the installation. The tracker ID in a launch address is another one.
const INSTALL_KEYS: [&str; 4] = [
    "AppInstallationId",
    "BrowserTrackerId",
    "WinInstallerDiceRoll",
    "WinPreExpDiceRoll",
];

/// `folder` is Roblox's `LocalStorage`.
pub(crate) fn clean(folder: &Path, install_ids: bool) -> CleanReport {
    let cookies = empty(&folder.join(COOKIES)).unwrap_or_else(|error| failed(COOKIES, &error));
    let (storage, removed) = scrub_file(&folder.join(STORAGE), install_ids)
        .unwrap_or_else(|error| (failed(STORAGE, &error), 0));
    CleanReport {
        cookies,
        storage,
        removed,
    }
}

fn failed(name: &'static str, error: &io::Error) -> FileClean {
    // The kind only: a parser's message can quote the file.
    tracing::warn!(file = name, kind = ?error.kind(), "a Roblox file was not cleaned");
    FileClean::Failed
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// The size of an ordinary file, or `None` when there is none. A link is not
/// followed.
fn size(path: &Path) -> io::Result<Option<u64>> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_file() => Ok(Some(found.len())),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The content is not read: it can hold a sign-in.
fn empty(path: &Path) -> io::Result<FileClean> {
    match size(path)? {
        None => return Ok(FileClean::Missing),
        Some(0) => return Ok(FileClean::AlreadyClean),
        Some(_) => {}
    }
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_len(0)?;
    file.sync_all()?;
    Ok(FileClean::Cleaned)
}

fn scrub_file(path: &Path, install_ids: bool) -> io::Result<(FileClean, usize)> {
    match size(path)? {
        None => return Ok((FileClean::Missing, 0)),
        Some(0) => return Ok((FileClean::AlreadyClean, 0)),
        Some(bytes) if bytes > LARGEST_STORAGE => return Err(invalid()),
        Some(_) => {}
    }
    let mut text = String::new();
    // It may have grown since.
    let limit = LARGEST_STORAGE + 1;
    File::open(path)?.take(limit).read_to_string(&mut text)?;
    if text.len() as u64 >= limit {
        return Err(invalid());
    }
    match scrub(&text, install_ids)? {
        None => Ok((FileClean::AlreadyClean, 0)),
        Some((clean, removed)) => {
            files::write_atomic(path, clean.as_bytes())?;
            Ok((FileClean::Cleaned, removed))
        }
    }
}

/// The text without its account entries and how many there were, or `None` when
/// it has none. Everything else keeps its order and exact spelling.
fn scrub(text: &str, install_ids: bool) -> io::Result<Option<(String, usize)>> {
    let entries = read(text.trim_start_matches('\u{feff}'))?;
    let gone = |key: &str| {
        ACCOUNT_KEYS.contains(&key)
            || install_ids && INSTALL_KEYS.contains(&key)
            || names_a_user(key)
    };
    let mut removed = 0;
    let clean = object(entries, &gone, 0, &mut removed)?;
    Ok(clean.map(|clean| (clean, removed)))
}

/// `u_<id>`, `player_<id>`, `<id>` or `GUAC:<id>:…`.
fn names_a_user(key: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if let Some(rest) = key.strip_prefix("GUAC:") {
        return rest.split_once(':').is_some_and(|(id, _)| number(id));
    }
    let id = key.strip_prefix("u_").or(key.strip_prefix("player_"));
    let id = id.unwrap_or(key);
    // Shorter numbers are more likely an index.
    id.len() >= 3 && number(id)
}

/// An object's entries in the order of the text.
struct Entries<'a>(Vec<(String, &'a RawValue)>);

impl<'de> Deserialize<'de> for Entries<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Entries<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }
        deserializer.deserialize_map(Reader)
    }
}

fn read(text: &str) -> io::Result<Vec<(String, &RawValue)>> {
    let Entries(entries) = serde_json::from_str(text).map_err(|_| invalid())?;
    Ok(entries)
}

fn quote(text: &str) -> io::Result<String> {
    serde_json::to_string(text).map_err(|_| invalid())
}

fn object(
    entries: Vec<(String, &RawValue)>,
    gone: &dyn Fn(&str) -> bool,
    depth: usize,
    removed: &mut usize,
) -> io::Result<Option<String>> {
    let mut changed = false;
    let mut kept = Vec::with_capacity(entries.len());
    for (key, raw) in entries {
        if gone(&key) {
            *removed += 1;
            changed = true;
            continue;
        }
        let new = value(raw.get(), depth + 1, removed)?;
        changed |= new.is_some();
        let text = new.as_deref().unwrap_or(raw.get());
        kept.push(format!("{}:{text}", quote(&key)?));
    }
    Ok(changed.then(|| format!("{{{}}}", kept.join(","))))
}

/// The value without entries that name a user, or `None` when it has none.
fn value(raw: &str, depth: usize, removed: &mut usize) -> io::Result<Option<String>> {
    if depth > DEEPEST {
        return Err(invalid());
    }
    match raw.as_bytes().first() {
        Some(b'{') => object(read(raw)?, &names_a_user, depth, removed),
        Some(b'[') => {
            let items: Vec<&RawValue> = serde_json::from_str(raw).map_err(|_| invalid())?;
            let mut changed = false;
            let mut kept = Vec::with_capacity(items.len());
            for item in items {
                let new = value(item.get(), depth + 1, removed)?;
                changed |= new.is_some();
                kept.push(new.unwrap_or_else(|| item.get().to_owned()));
            }
            Ok(changed.then(|| format!("[{}]", kept.join(","))))
        }
        Some(b'"') => {
            let text: String = serde_json::from_str(raw).map_err(|_| invalid())?;
            let inner = text.trim();
            // Many values are documents of their own, kept as text.
            let document =
                inner.starts_with(['{', '[']) && serde_json::from_str::<IgnoredAny>(inner).is_ok();
            if !document {
                return Ok(None);
            }
            let new = value(inner, depth + 1, removed)?;
            new.map(|new| quote(&new)).transpose()
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
#[path = "privacy_tests.rs"]
mod tests;
