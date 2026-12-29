//! The vault file.
//!
//! All integers are little-endian:
//!
//! ```text
//! magic "RAMVAULT" | version u16 | key source u8
//! source 1 (DPAPI):    blob length u32 | DPAPI blob of the data key
//! source 2 (password): salt [16] | Argon2id m KiB u32 | t u32 | p u32
//! nonce [24] | XChaCha20-Poly1305 ciphertext and tag
//! SHA-256 of everything above [32]      (since version 2)
//! ```
//!
//! Everything before the ciphertext is authenticated as associated data. The
//! checksum only tells damage apart from a wrong key: version 1 has none, so
//! there a changed or cut file can look like the wrong password or user.

use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20poly1305::aead::{Aead, AeadInPlace, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use ram_core::VaultError;
use ram_core::traits::VaultKey;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::win;

const MAGIC: &[u8; 8] = b"RAMVAULT";
const VERSION: u16 = 2;
const CHECKSUM: usize = 32;
const SOURCE_DPAPI: u8 = 1;
const SOURCE_PASSWORD: u8 = 2;
const MAX_BLOB: usize = 64 * 1024;

// Limits on what a file may ask for, so a hostile header cannot exhaust memory
// or run for hours.
pub(crate) const MAX_M_KIB: u32 = 256 * 1024;
pub(crate) const MAX_T: u32 = 10;
pub(crate) const MAX_P: u32 = 4;

#[derive(Clone, Copy, Debug)]
pub(crate) struct KdfParams {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            m_kib: 64 * 1024,
            t: 3,
            p: 1,
        }
    }
}

enum Source<'a> {
    Dpapi(&'a [u8]),
    Password([u8; 16], KdfParams),
}

struct Header<'a> {
    source: Source<'a>,
    nonce: [u8; 24],
    /// The header exactly as stored.
    aad: &'a [u8],
    body: &'a [u8],
}

pub(crate) type DataKey = Zeroizing<[u8; 32]>;

fn truncated() -> VaultError {
    VaultError::Corrupt("the file is cut short")
}

fn array<const N: usize>(rest: &mut &[u8]) -> Result<[u8; N], VaultError> {
    let (head, tail) = rest.split_first_chunk::<N>().ok_or_else(truncated)?;
    *rest = tail;
    Ok(*head)
}

fn parse(file: &[u8]) -> Result<Header<'_>, VaultError> {
    let mut rest = file;
    if &array::<8>(&mut rest)? != MAGIC {
        return Err(VaultError::Corrupt("not an account file"));
    }
    match u16::from_le_bytes(array(&mut rest)?) {
        1 => {}
        VERSION => {
            let (checked, sum) = file.split_last_chunk::<CHECKSUM>().ok_or_else(truncated)?;
            if Sha256::digest(checked).as_slice() != sum {
                return Err(VaultError::Corrupt("the file is damaged or cut short"));
            }
            let end = rest.len().checked_sub(CHECKSUM).ok_or_else(truncated)?;
            rest = &rest[..end];
        }
        0 => return Err(VaultError::Corrupt("unknown version")),
        found => return Err(VaultError::TooNew { found }),
    }
    let source = match array::<1>(&mut rest)?[0] {
        SOURCE_DPAPI => {
            let length = u32::from_le_bytes(array(&mut rest)?) as usize;
            if length > MAX_BLOB {
                return Err(VaultError::Corrupt("oversized key"));
            }
            let (blob, tail) = rest.split_at_checked(length).ok_or_else(truncated)?;
            rest = tail;
            Source::Dpapi(blob)
        }
        SOURCE_PASSWORD => {
            let salt = array(&mut rest)?;
            let params = KdfParams {
                m_kib: u32::from_le_bytes(array(&mut rest)?),
                t: u32::from_le_bytes(array(&mut rest)?),
                p: u32::from_le_bytes(array(&mut rest)?),
            };
            if params.m_kib > MAX_M_KIB || params.t > MAX_T || params.p > MAX_P {
                return Err(VaultError::Corrupt("key settings out of range"));
            }
            Source::Password(salt, params)
        }
        _ => return Err(VaultError::Corrupt("unknown key source")),
    };
    let nonce = array(&mut rest)?;
    // `rest` stops before the checksum, so its end is not the end of `file`.
    let start = rest.as_ptr() as usize - file.as_ptr() as usize;
    Ok(Header {
        source,
        nonce,
        aad: &file[..start],
        body: rest,
    })
}

pub(crate) fn needs_password(file: &[u8]) -> Result<bool, VaultError> {
    Ok(matches!(parse(file)?.source, Source::Password(..)))
}

/// Refuses to let an older app write over a newer file.
pub(crate) fn check_not_newer(file: &[u8]) -> Result<(), VaultError> {
    match parse(file) {
        Err(error @ VaultError::TooNew { .. }) => Err(error),
        _ => Ok(()),
    }
}

pub(crate) fn derive(
    password: &str,
    salt: &[u8; 16],
    params: KdfParams,
) -> Result<DataKey, VaultError> {
    let bad = |_| VaultError::Corrupt("key settings out of range");
    let params = Params::new(params.m_kib, params.t, params.p, Some(32)).map_err(bad)?;
    let mut memory = Zeroizing::new(vec![Block::new(); params.block_count()]);
    let mut key = DataKey::default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(password.as_bytes(), salt, &mut key[..], &mut memory[..])
        .map_err(bad)?;
    Ok(key)
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes)
}

pub(crate) fn cipher(key: &DataKey) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(Key::from_slice(&key[..]))
}

/// Encrypts `plain` into a whole file. Also returns the data key, so that the
/// read-back check does not derive it again.
pub(crate) fn seal(
    mut plain: Zeroizing<Vec<u8>>,
    key: &VaultKey,
    kdf: KdfParams,
) -> Result<(Vec<u8>, DataKey), VaultError> {
    let mut file = MAGIC.to_vec();
    file.extend(VERSION.to_le_bytes());
    let data_key = match key {
        VaultKey::WindowsUser => {
            let data_key = Zeroizing::new(random::<32>()?);
            // Flags 0: current user scope, never the whole machine.
            let blob = win::protect(&data_key[..], &[], 0)?;
            let length =
                u32::try_from(blob.len()).map_err(|_| VaultError::Corrupt("oversized key"))?;
            file.push(SOURCE_DPAPI);
            file.extend(length.to_le_bytes());
            file.extend(blob);
            data_key
        }
        VaultKey::Password(password) => {
            let salt = random::<16>()?;
            file.push(SOURCE_PASSWORD);
            file.extend(salt);
            for value in [kdf.m_kib, kdf.t, kdf.p] {
                file.extend(value.to_le_bytes());
            }
            derive(password.expose(), &salt, kdf)?
        }
    };
    let nonce = random::<24>()?;
    file.extend(nonce);
    let tag = cipher(&data_key)
        .encrypt_in_place_detached(XNonce::from_slice(&nonce), &file, &mut plain)
        .map_err(|_| VaultError::Corrupt("too much data to encrypt"))?;
    file.extend_from_slice(&plain);
    file.extend_from_slice(&tag);
    let sum = Sha256::digest(&file);
    file.extend_from_slice(&sum);
    Ok((file, data_key))
}

fn decrypt(header: &Header<'_>, key: &DataKey) -> Option<Zeroizing<Vec<u8>>> {
    let payload = Payload {
        msg: header.body,
        aad: header.aad,
    };
    cipher(key)
        .decrypt(XNonce::from_slice(&header.nonce), payload)
        .ok()
        .map(Zeroizing::new)
}

/// Decrypts a file whose data key is already known.
pub(crate) fn open_with(file: &[u8], key: &DataKey) -> Option<Zeroizing<Vec<u8>>> {
    decrypt(&parse(file).ok()?, key)
}

/// A password given for a Windows-user file is ignored.
pub(crate) fn open(file: &[u8], key: &VaultKey) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let header = parse(file)?;
    match header.source {
        Source::Dpapi(blob) => {
            let secret = win::unprotect(blob, &[]).map_err(|_| VaultError::WrongUserOrPc)?;
            let data_key: DataKey = Zeroizing::new(
                secret[..]
                    .try_into()
                    .map_err(|_| VaultError::Corrupt("wrong key length"))?,
            );
            decrypt(&header, &data_key).ok_or(VaultError::Corrupt("failed authentication"))
        }
        Source::Password(salt, params) => {
            let VaultKey::Password(password) = key else {
                return Err(VaultError::PasswordRequired);
            };
            let data_key = derive(password.expose(), &salt, params)?;
            decrypt(&header, &data_key).ok_or(VaultError::Decrypt)
        }
    }
}
