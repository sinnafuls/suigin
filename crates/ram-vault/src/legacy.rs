//! Import of `AccountData.json` in its three containers. Nothing here shares a
//! key derivation with the new vault. See `docs/legacy-formats.md`.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use argon2::{Algorithm, Argon2, Block, Params, Version};
use crypto_secretbox::aead::{AeadInPlace, KeyInit};
use crypto_secretbox::{Key, Nonce, Tag, XSalsa20Poly1305};
use ram_core::account::DEFAULT_GROUP;
use ram_core::instance::WindowRect;
use ram_core::traits::{ImportPreview, ImportProblem, LegacyImporter, VaultData};
use ram_core::{
    Account, AccountRecord, BrowserTrackerId, JobId, JoinTarget, PlaceId, PrivateCode,
    SecretString, UserId, VaultError,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use sha2::{Digest, Sha512};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use zeroize::Zeroizing;

use crate::{read_bounded, sidecar, win};

const RAM_HEADER: &[u8; 64] = b"Roblox Account Manager created by ic3w0lf22 @ github.com .......";
/// The typo is part of the original bytes.
const ENTROPY: &[u8; 56] = b"ROBLOX ACCOUNT MANAGER | :) | BROUGHT TO YOU BUY ic3w0lf";
/// Start of every DPAPI blob: version 1 and the provider GUID.
const DPAPI_MAGIC: &[u8] = &[1, 0, 0, 0, 0xd0, 0x8c, 0x9d, 0xdf];

/// Reads files of the original app, with read access only.
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyFiles;

impl LegacyFiles {
    pub fn new() -> Self {
        Self
    }
}

impl LegacyImporter for LegacyFiles {
    fn needs_password(&self, account_file: &Path) -> Result<bool, VaultError> {
        let mut start = Vec::with_capacity(RAM_HEADER.len());
        File::open(account_file)?
            .take(RAM_HEADER.len() as u64)
            .read_to_end(&mut start)?;
        Ok(start == RAM_HEADER)
    }

    fn preview(
        &self,
        account_file: &Path,
        password: Option<&SecretString>,
    ) -> Result<ImportPreview, VaultError> {
        let plain = decrypt(read_bounded(account_file)?, password)?;
        let name = account_file
            .file_name()
            .unwrap_or(OsStr::new("account file"))
            .to_string_lossy();
        let mut preview = ImportPreview::default();
        if !plain.is_empty() {
            accounts(&plain, &name, &mut preview)?;
        }
        if preview.data.accounts.is_empty() && preview.problems.is_empty() {
            preview.problems.push(problem(&name, "holds no accounts"));
        }
        let folder = account_file.parent().unwrap_or(Path::new(""));
        sidecar::read(folder, &mut preview.data, &mut preview.problems);
        Ok(preview)
    }
}

pub(crate) fn problem(item: &str, detail: &str) -> ImportProblem {
    ImportProblem {
        item: item.to_owned(),
        detail: detail.to_owned(),
    }
}

/// The JSON inside the container. Empty for an empty file.
fn decrypt(
    file: Zeroizing<Vec<u8>>,
    password: Option<&SecretString>,
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    if file.is_empty() {
        return Ok(file);
    }
    if file.starts_with(RAM_HEADER) {
        let password = password.ok_or(VaultError::PasswordRequired)?;
        return unlock(&file[RAM_HEADER.len()..], password);
    }
    if let Ok(plain) = win::unprotect(&file, ENTROPY) {
        return Ok(plain);
    }
    if file.starts_with(DPAPI_MAGIC) {
        return Err(VaultError::WrongUserOrPc);
    }
    Ok(file)
}

/// The key of a password-locked file: Argon2i over the SHA-512 of the password.
fn legacy_key(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let bad = |_| VaultError::Corrupt("the old key could not be derived");
    let prehash = Zeroizing::new(<[u8; 64]>::from(Sha512::digest(password.as_bytes())));
    let params = Params::new(128 * 1024, 6, 1, Some(32)).map_err(bad)?;
    let mut memory = Zeroizing::new(vec![Block::new(); params.block_count()]);
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2i, Version::V0x13, params)
        .hash_password_into_with_memory(&prehash[..], salt, &mut key[..], &mut memory[..])
        .map_err(bad)?;
    Ok(key)
}

/// `salt[16] | nonce[24] | tag[16] | ciphertext`.
fn unlock(body: &[u8], password: &SecretString) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let cut = || VaultError::Corrupt("the file is cut short");
    let (salt, rest) = body.split_first_chunk::<16>().ok_or_else(cut)?;
    let (nonce, rest) = rest.split_first_chunk::<24>().ok_or_else(cut)?;
    let (tag, sealed) = rest.split_first_chunk::<16>().ok_or_else(cut)?;
    let key = legacy_key(password.expose(), salt)?;
    let mut plain = Zeroizing::new(sealed.to_vec());
    XSalsa20Poly1305::new(Key::from_slice(&key[..]))
        .decrypt_in_place_detached(
            Nonce::from_slice(nonce),
            b"",
            &mut plain,
            Tag::from_slice(tag),
        )
        .map_err(|_| VaultError::Decrypt)?;
    Ok(plain)
}

/// Each member is kept raw so that one bad value does not cost the account.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OldAccount<'a> {
    #[serde(borrow)]
    security_token: Option<&'a RawValue>,
    username: Option<&'a RawValue>,
    last_use: Option<&'a RawValue>,
    #[serde(rename = "UserID")]
    user_id: Option<&'a RawValue>,
    fields: Option<&'a RawValue>,
    last_attempted_refresh: Option<&'a RawValue>,
    #[serde(rename = "BrowserTrackerID")]
    browser_tracker_id: Option<&'a RawValue>,
    group: Option<&'a RawValue>,
    alias: Option<&'a RawValue>,
    description: Option<&'a RawValue>,
    password: Option<&'a RawValue>,
    region: Option<&'a RawValue>,
}

pub(crate) fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

fn accounts(plain: &[u8], file: &str, preview: &mut ImportPreview) -> Result<(), VaultError> {
    let list: Vec<&RawValue> = serde_json::from_slice(strip_bom(plain))
        .map_err(|_| VaultError::Corrupt("not a list of accounts"))?;
    for (index, raw) in list.into_iter().enumerate() {
        let number = format!("{file}: account {}", index + 1);
        // A JSON array would otherwise be read member by member.
        let parsed = raw
            .get()
            .starts_with('{')
            .then(|| serde_json::from_str::<OldAccount<'_>>(raw.get()).ok())
            .flatten();
        match parsed {
            Some(old) => account(
                &old,
                file,
                &number,
                &mut preview.data,
                &mut preview.problems,
            ),
            None => preview
                .problems
                .push(problem(&number, "skipped: not a readable account")),
        }
    }
    Ok(())
}

/// Only something shaped like a Roblox username is quoted in a problem, so a
/// misplaced cookie or password never is.
fn printable(username: &str) -> bool {
    (1..=20).contains(&username.len())
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn account(
    old: &OldAccount<'_>,
    file: &str,
    number: &str,
    data: &mut VaultData,
    problems: &mut Vec<ImportProblem>,
) {
    let mut bad = Vec::new();
    let username: String = value(old.username, "Username", &mut bad).unwrap_or_default();
    let item = if printable(&username) {
        format!("{file}: {username}")
    } else {
        number.to_owned()
    };

    let cookie: Option<String> = value(old.security_token, "SecurityToken", &mut bad);
    let cookie = cookie.filter(|c| !c.is_empty()).map(SecretString::new);
    if username.is_empty() && cookie.is_none() {
        problems.push(problem(&item, "skipped: no username and no cookie"));
        return;
    }
    if cookie.is_none() {
        problems.push(problem(&item, "has no cookie; sign in again"));
    }
    let password: Option<String> = value(old.password, "Password", &mut bad);
    let password = password.filter(|p| !p.is_empty()).map(SecretString::new);

    let mut account = Account {
        username,
        user_id: UserId(value(old.user_id, "UserID", &mut bad).unwrap_or(0)),
        alias: value(old.alias, "Alias", &mut bad).unwrap_or_default(),
        description: value(old.description, "Description", &mut bad).unwrap_or_default(),
        group: value(old.group, "Group", &mut bad)
            .filter(|group: &String| !group.is_empty())
            .unwrap_or_else(|| DEFAULT_GROUP.to_owned()),
        last_used: date(old.last_use, "LastUse", &mut bad),
        last_refresh_attempt: date(old.last_attempted_refresh, "LastAttemptedRefresh", &mut bad),
        ..Account::default()
    };
    let tracker: Option<String> = value(old.browser_tracker_id, "BrowserTrackerID", &mut bad);
    if let Some(tracker) = tracker.filter(|t| !t.is_empty()) {
        match tracker.parse() {
            Ok(id) => account.browser_tracker_id = Some(BrowserTrackerId(id)),
            Err(_) => bad.push("BrowserTrackerID"),
        }
    }
    let fields: Option<BTreeMap<String, serde_json::Value>> =
        value(old.fields, "Fields", &mut bad).unwrap_or_default();
    for (key, field) in fields.unwrap_or_default() {
        match field {
            serde_json::Value::String(text) => {
                account.fields.insert(key, text);
            }
            other @ (serde_json::Value::Number(_) | serde_json::Value::Bool(_)) => {
                account.fields.insert(key, other.to_string());
            }
            serde_json::Value::Null => {}
            _ => bad.push("Fields"),
        }
    }
    let region: Option<Option<String>> = value(old.region, "Region", &mut bad);
    if let Some(region) = region.flatten() {
        account.fields.entry("Region".to_owned()).or_insert(region);
    }
    lift_fields(&mut account, &item, problems);

    bad.dedup();
    for name in bad {
        problems.push(problem(
            &item,
            &format!("{name} was unreadable and left out"),
        ));
    }
    data.accounts.push(AccountRecord {
        account,
        cookie,
        password,
    });
}

/// Moves the known custom fields into their own members. A value that cannot be
/// understood stays a custom field.
fn lift_fields(account: &mut Account, item: &str, problems: &mut Vec<ImportProblem>) {
    let fields = &mut account.fields;
    let place = fields
        .get("SavedPlaceId")
        .and_then(|text| text.trim().parse().ok())
        .filter(|place| *place > 0);
    if let Some(place) = place {
        let job = fields.get("SavedJobId").map_or("", |job| job.trim());
        match join_target(PlaceId(place), job) {
            Some(target) => {
                account.saved_target = Some(target);
                fields.remove("SavedJobId");
            }
            None => {
                account.saved_target = Some(JoinTarget::Place {
                    place: PlaceId(place),
                });
                problems.push(problem(item, "the saved job ID was not understood"));
            }
        }
        fields.remove("SavedPlaceId");
    }

    const WINDOW: [&str; 4] = [
        "Window_Position_X",
        "Window_Position_Y",
        "Window_Width",
        "Window_Height",
    ];
    let number = |key: &str| fields.get(key)?.trim().parse::<i32>().ok();
    let size = |key: &str| u32::try_from(number(key)?).ok().filter(|size| *size > 0);
    let window = (|| {
        Some(WindowRect {
            x: number(WINDOW[0])?,
            y: number(WINDOW[1])?,
            width: size(WINDOW[2])?,
            height: size(WINDOW[3])?,
        })
    })();
    if window.is_some() {
        account.window = window;
        for key in WINDOW {
            fields.remove(key);
        }
    }

    if fields
        .get("NoCookieRefresh")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    {
        account.skip_auto_refresh = true;
        fields.remove("NoCookieRefresh");
    }
}

/// What the original's "Job ID" box held: nothing, a job ID or a private
/// server link. `None` for anything else.
pub(crate) fn join_target(place: PlaceId, job: &str) -> Option<JoinTarget> {
    if job.is_empty() {
        return Some(JoinTarget::Place { place });
    }
    if let Ok(job) = uuid::Uuid::parse_str(job) {
        return Some(if job.is_nil() {
            JoinTarget::Place { place }
        } else {
            JoinTarget::Server {
                place,
                job: JobId(job),
            }
        });
    }
    let (_, after) = job.split_once("privateServerLinkCode=")?;
    let code = after.split(['&', '#']).next().unwrap_or_default();
    let valid = !code.is_empty()
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then(|| JoinTarget::PrivateServer {
        place,
        link_code: PrivateCode(code.to_owned()),
        access_code: None,
    })
}

fn value<T: DeserializeOwned + Default>(
    raw: Option<&RawValue>,
    name: &'static str,
    bad: &mut Vec<&'static str>,
) -> Option<T> {
    // `null` is the same as absent. The serde error is dropped: it can quote
    // the value.
    let parsed = serde_json::from_str::<Option<T>>(raw?.get());
    if parsed.is_err() {
        bad.push(name);
    }
    parsed.ok().flatten()
}

/// A Newtonsoft date. One without an offset is read as UTC, and year 1 means
/// never.
fn date(
    raw: Option<&RawValue>,
    name: &'static str,
    bad: &mut Vec<&'static str>,
) -> Option<OffsetDateTime> {
    let mut text: String = value(raw, name, bad)?;
    let time = text.split_once('T').map_or("", |(_, time)| time);
    if !time.ends_with('Z') && !time.contains(['+', '-']) {
        text.push('Z');
    }
    match OffsetDateTime::parse(&text, &Rfc3339) {
        Ok(date) => (date.year() > 1).then_some(date),
        Err(_) => {
            bad.push(name);
            None
        }
    }
}

#[cfg(test)]
mod tests;
