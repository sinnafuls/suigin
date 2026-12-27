//! The signed description of a release.

use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{InstallKind, UpdateError};

pub(crate) const MANIFEST: &str = "update.json";
pub(crate) const SIGNATURE: &str = "update.json.minisig";
const PRODUCT: &str = "suigin";
// shortcut: a download is held in memory; stream to disk when a package passes 300 MiB
const MAX_FILE: u64 = 300 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct Manifest {
    product: String,
    version: Version,
    files: Vec<SignedFile>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct SignedFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// The name a release's file must have. `packaging/package.ps1` uses the same.
pub(crate) fn file_name(version: &Version, kind: InstallKind) -> String {
    let end = match kind {
        InstallKind::Portable => "portable.zip",
        InstallKind::Installed => "setup.exe",
    };
    format!("{PRODUCT}-{version}-x64-{end}")
}

impl Manifest {
    /// Nothing is read from `bytes` before the signature over them holds.
    pub(crate) fn verified(
        bytes: &[u8],
        signature: &[u8],
        key: &PublicKey,
    ) -> Result<Self, UpdateError> {
        let signature = std::str::from_utf8(signature)
            .ok()
            .and_then(|text| Signature::decode(text).ok())
            .ok_or(UpdateError::BadSignature)?;
        key.verify(bytes, &signature, false)
            .map_err(|_| UpdateError::BadSignature)?;
        serde_json::from_slice(bytes).map_err(|_| UpdateError::Malformed("the release manifest"))
    }

    pub(crate) fn file_for(
        &self,
        offered: &Version,
        kind: InstallKind,
    ) -> Result<SignedFile, UpdateError> {
        if self.product != PRODUCT {
            return Err(UpdateError::Mismatch("another program"));
        }
        if self.version != *offered {
            return Err(UpdateError::Mismatch("another version"));
        }
        let wanted = file_name(offered, kind);
        let file = self
            .files
            .iter()
            .find(|file| file.name == wanted)
            .ok_or(UpdateError::Mismatch("the file is not listed"))?;
        if file.size > MAX_FILE {
            return Err(UpdateError::TooLarge);
        }
        Ok(file.clone())
    }
}

impl SignedFile {
    pub(crate) fn check(&self, bytes: &[u8]) -> Result<(), UpdateError> {
        if (bytes.len() as u64) < self.size {
            return Err(UpdateError::Truncated);
        }
        if bytes.len() as u64 != self.size
            || !hex(&digest(bytes)).eq_ignore_ascii_case(&self.sha256)
        {
            return Err(UpdateError::Mismatch("the file was changed"));
        }
        Ok(())
    }
}

pub(crate) fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
