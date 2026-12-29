//! The portable account file: some accounts under a password.
//!
//! All integers are little-endian:
//!
//! ```text
//! magic "SUIGNEXP" | version u16 | salt [16] | Argon2id m KiB u32 | t u32 | p u32
//! nonce [24] | XChaCha20-Poly1305 ciphertext and tag
//! ```
//!
//! Everything before the ciphertext is authenticated as associated data. The
//! magic differs from the vault's, so neither is ever taken for the other.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use chacha20poly1305::XNonce;
use chacha20poly1305::aead::{Aead, AeadInPlace, Payload};
use ram_core::{AccountRecord, SecretString, VaultError};
use zeroize::Zeroizing;

use crate::disk;
use crate::format::{self, KdfParams, MAX_M_KIB, MAX_P, MAX_T};

const MAGIC: &[u8; 8] = b"SUIGNEXP";
const VERSION: u16 = 1;
const HEADER: usize = 8 + 2 + 16 + 3 * 4 + 24;
const TAG: usize = 16;
/// Far above thousands of accounts.
const MAX_BYTES: usize = 8 * 1024 * 1024;

fn not_an_export() -> VaultError {
    VaultError::Corrupt("not an account export")
}

fn too_much() -> VaultError {
    VaultError::Corrupt("too much data for one export")
}

fn seal(
    mut plain: Zeroizing<Vec<u8>>,
    password: &SecretString,
    kdf: KdfParams,
) -> Result<Vec<u8>, VaultError> {
    if plain.len() > MAX_BYTES - HEADER - TAG {
        return Err(too_much());
    }
    let salt = format::random::<16>()?;
    let nonce = format::random::<24>()?;
    let mut file = Vec::with_capacity(HEADER + plain.len() + TAG);
    file.extend_from_slice(MAGIC);
    file.extend(VERSION.to_le_bytes());
    file.extend(salt);
    for value in [kdf.m_kib, kdf.t, kdf.p] {
        file.extend(value.to_le_bytes());
    }
    file.extend(nonce);
    let key = format::derive(password.expose(), &salt, kdf)?;
    let tag = format::cipher(&key)
        .encrypt_in_place_detached(XNonce::from_slice(&nonce), &file, &mut plain)
        .map_err(|_| too_much())?;
    file.extend_from_slice(&plain);
    file.extend_from_slice(&tag);
    Ok(file)
}

fn array<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], VaultError> {
    let (head, tail) = rest.split_first_chunk::<N>().ok_or_else(not_an_export)?;
    *rest = tail;
    Ok(*head)
}

fn unseal(file: &[u8], password: &SecretString) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    if file.len() > MAX_BYTES {
        return Err(too_much());
    }
    let mut rest = file;
    if &array::<8>(&mut rest)? != MAGIC {
        return Err(not_an_export());
    }
    match u16::from_le_bytes(array(&mut rest)?) {
        VERSION => {}
        0 => return Err(not_an_export()),
        found => return Err(VaultError::TooNew { found }),
    }
    let salt = array(&mut rest)?;
    let kdf = KdfParams {
        m_kib: u32::from_le_bytes(array(&mut rest)?),
        t: u32::from_le_bytes(array(&mut rest)?),
        p: u32::from_le_bytes(array(&mut rest)?),
    };
    // Before any work: a hostile header must not choose what it costs.
    if kdf.m_kib > MAX_M_KIB || kdf.t > MAX_T || kdf.p > MAX_P {
        return Err(VaultError::Corrupt("key settings out of range"));
    }
    let nonce: [u8; 24] = array(&mut rest)?;
    let key = format::derive(password.expose(), &salt, kdf)?;
    let payload = Payload {
        msg: rest,
        aad: &file[..HEADER],
    };
    format::cipher(&key)
        .decrypt(XNonce::from_slice(&nonce), payload)
        .map(Zeroizing::new)
        .map_err(|_| VaultError::Decrypt)
}

/// Only a file that is already an export may be written over.
fn check_replaceable(path: &Path) -> Result<(), VaultError> {
    let mut start = Vec::new();
    match File::open(path) {
        Ok(file) => file.take(MAGIC.len() as u64).read_to_end(&mut start)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if start == MAGIC {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::AlreadyExists).into())
    }
}

pub(crate) fn write(
    path: &Path,
    records: &[AccountRecord],
    password: &SecretString,
    kdf: KdfParams,
) -> Result<(), VaultError> {
    check_replaceable(path)?;
    let file = seal(disk::encode_records(records)?, password, kdf)?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(
        ".tmp-{:016x}",
        u64::from_le_bytes(format::random()?)
    ));
    let written = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        out.write_all(&file)?;
        out.sync_all()?;
        drop(out);
        fs::rename(&temp, path)
    })();
    if written.is_err() {
        // Nothing to do if this fails too: the file is encrypted.
        let _ = fs::remove_file(&temp);
    }
    Ok(written?)
}

pub(crate) fn read(path: &Path, password: &SecretString) -> Result<Vec<AccountRecord>, VaultError> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_BYTES as u64 {
        return Err(too_much());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    disk::decode_records(&unseal(&bytes, password)?)
}

#[cfg(test)]
mod tests {
    use ram_core::{Account, UserId};

    use super::*;

    const CHEAP: KdfParams = KdfParams {
        m_kib: 8,
        t: 1,
        p: 1,
    };

    fn records() -> Vec<AccountRecord> {
        vec![AccountRecord {
            account: Account {
                user_id: UserId(1),
                username: "fake_one".to_owned(),
                ..Account::default()
            },
            cookie: Some("FAKE-COOKIE-1".into()),
            password: Some("FAKE-PASSWORD-1".into()),
        }]
    }

    fn contains(bytes: &[u8], text: &str) -> bool {
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    }

    #[test]
    fn a_file_comes_back_and_shows_nothing_in_the_clear() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("some.suigin");
        let password: SecretString = "FAKE-EXPORT-PASSWORD".into();
        let records = records();
        write(&path, &records, &password, CHEAP).unwrap();
        let first = fs::read(&path).unwrap();
        for text in ["FAKE-COOKIE-1", "FAKE-PASSWORD-1", "fake_one", "RAMVAULT"] {
            assert!(!contains(&first, text), "{text}");
        }

        let back = read(&path, &password).unwrap();
        assert_eq!(back[0].account, records[0].account);
        assert_eq!(back[0].cookie.as_ref().unwrap().expose(), "FAKE-COOKIE-1");
        assert!(!format!("{back:?}").contains("FAKE-COOKIE"));

        // A new salt and nonce every time, over an earlier export.
        write(&path, &records, &password, CHEAP).unwrap();
        let second = fs::read(&path).unwrap();
        assert_ne!(first[10..26], second[10..26]);
        assert_ne!(first[38..HEADER], second[38..HEADER]);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_wrong_password_or_a_changed_file_is_refused() {
        let password: SecretString = "right".into();
        let plain = disk::encode_records(&records()).unwrap();
        let file = seal(plain, &password, CHEAP).unwrap();
        assert!(matches!(
            unseal(&file, &"wrong".into()),
            Err(VaultError::Decrypt)
        ));
        // Magic, version, salt, settings, nonce, body and tag.
        for at in [0, 8, 10, 26, 38, HEADER, file.len() - 1] {
            let mut changed = file.clone();
            changed[at] ^= 1;
            assert!(unseal(&changed, &password).is_err(), "byte {at}");
        }
        for length in [0, 7, HEADER - 1, HEADER, file.len() - 1] {
            assert!(unseal(&file[..length], &password).is_err(), "{length}");
        }
        let mut costly = file.clone();
        costly[26..30].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            unseal(&costly, &password),
            Err(VaultError::Corrupt("key settings out of range"))
        ));
        assert!(unseal(&vec![0; MAX_BYTES + 1], &password).is_err());
        let huge = Zeroizing::new(vec![0; MAX_BYTES]);
        assert!(seal(huge, &password, CHEAP).is_err());
    }

    #[test]
    fn another_file_is_never_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("vault.ram");
        fs::write(&path, b"RAMVAULT and the accounts").unwrap();
        assert!(write(&path, &records(), &"p".into(), CHEAP).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"RAMVAULT and the accounts");
    }
}
