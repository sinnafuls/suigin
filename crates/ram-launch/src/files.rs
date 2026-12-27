//! Writing Roblox's settings files, and holding its cookie file.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

/// Replaces `path` so that a reader sees the old content or the new, never a
/// part of either.
pub(crate) fn write_atomic(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", Uuid::new_v4().simple()));
    let temporary = Path::new(&temporary);
    let written = File::create_new(temporary)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    written
}

/// Puts the user's `ClientAppSettings.json` next to the client, replacing what
/// is there.
pub(crate) fn apply_client_settings(source: &Path, version_folder: &Path) -> io::Result<()> {
    let content = std::fs::read(source)?;
    let json = content.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&content);
    if !serde_json::from_slice::<serde_json::Value>(json).is_ok_and(|value| value.is_object()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the custom client settings file is not a JSON object",
        ));
    }
    let folder = version_folder.join("ClientSettings");
    std::fs::create_dir_all(&folder)?;
    write_atomic(&folder.join("ClientAppSettings.json"), json)
}

/// Opens the client's cookie file so that others can read it but not write,
/// replace or delete it, for as long as the handle lives. Nothing is read from
/// it or written to it. Read access is requested only because Windows ignores
/// the share mode of a handle that asks for none.
///
/// Meant to avoid error 773 with several clients. Its effect is unproven: see
/// `docs/platform.md`, "Error 773".
pub(crate) fn hold_open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_file_can_be_read_but_not_changed_until_dropped() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cookies");
        std::fs::write(&path, b"original").unwrap();
        let held = hold_open(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert!(std::fs::write(&path, b"changed").is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert!(write_atomic(&path, b"changed").is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        drop(held);
        write_atomic(&path, b"changed").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"changed");
    }

    #[test]
    fn only_a_json_object_is_applied() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("custom.json");
        let target = folder.path().join(r"ClientSettings\ClientAppSettings.json");
        for bad in ["[1]", "1", "{", ""] {
            std::fs::write(&source, bad).unwrap();
            let error = apply_client_settings(&source, folder.path()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{bad}");
            assert!(!target.exists());
        }
        std::fs::write(&source, "\u{feff}{\"a\":1}").unwrap();
        apply_client_settings(&source, folder.path()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"{\"a\":1}");
    }
}
