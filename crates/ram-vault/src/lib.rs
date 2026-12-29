//! Encrypted account storage, backups and legacy import.

mod disk;
mod export;
mod format;
mod legacy;
mod sidecar;
mod vault;
mod win;

pub use legacy::LegacyFiles;
pub use vault::FileVault;

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use zeroize::Zeroizing;

/// Far above any real account file, so a wrong or hostile file is not loaded.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// Reads a whole file through a handle with read access only. The buffer is
/// wiped on drop, since a plain JSON account file holds cookies.
fn read_bounded(path: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    let too_large = || io::Error::new(io::ErrorKind::FileTooLarge, "the file is too large");
    if length > MAX_FILE_BYTES {
        return Err(too_large());
    }
    let capacity = usize::try_from(length).map_err(|_| too_large())?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(capacity + 1));
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}
