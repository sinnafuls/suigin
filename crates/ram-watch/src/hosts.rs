//! [`HostControl`] on this PC. A process is a host's only when its full path is
//! the approved program's.

use std::path::Path;
use std::process::Command;

use ram_core::error::WatchError;
use ram_core::scripts::HostControl;

use crate::processes::watch_error;
use crate::win::{self, Access, Process};

/// Script host programs. Ending one is only ever done for a restart the user
/// asked for.
#[derive(Default)]
pub struct WindowsHosts;

/// Whether the process's program is `wanted`, a canonical path.
fn runs(process: &Process, wanted: &Path) -> Result<bool, WatchError> {
    let path = process.image_path().map_err(watch_error)?;
    Ok(Path::new(&path)
        .canonicalize()
        .is_ok_and(|path| path.as_os_str().eq_ignore_ascii_case(wanted.as_os_str())))
}

/// The processes running exactly `exe`.
fn of(exe: &Path) -> Result<Vec<u32>, WatchError> {
    let wanted = exe.canonicalize().map_err(WatchError::Os)?;
    let name = wanted.file_name().unwrap_or_default().to_string_lossy();
    let mut found = Vec::new();
    for (pid, image) in win::processes().map_err(watch_error)? {
        if !image.eq_ignore_ascii_case(&name) {
            continue;
        }
        // One that cannot be asked, such as an elevated one, may be the host.
        let process = Process::open(pid, Access::Query).map_err(watch_error)?;
        if runs(&process, &wanted)? {
            found.push(pid);
        }
    }
    Ok(found)
}

impl HostControl for WindowsHosts {
    fn running(&self, exe: &Path) -> Result<bool, WatchError> {
        Ok(!of(exe)?.is_empty())
    }

    fn start(&self, exe: &Path) -> Result<(), WatchError> {
        let mut command = Command::new(exe);
        if let Some(folder) = exe.parent() {
            command.current_dir(folder);
        }
        command.spawn().map(drop).map_err(WatchError::Os)
    }

    fn stop(&self, exe: &Path) -> Result<(), WatchError> {
        let wanted = exe.canonicalize().map_err(WatchError::Os)?;
        for pid in of(exe)? {
            let process = Process::open(pid, Access::Terminate).map_err(watch_error)?;
            // The PID may have been reused since the search.
            if runs(&process, &wanted)? {
                process.terminate().map_err(watch_error)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_alone_does_not_make_a_process_the_host() {
        let own = std::env::current_exe().unwrap();
        assert!(WindowsHosts.running(&own).unwrap());
        let folder = tempfile::tempdir().unwrap();
        let other = folder.path().join(own.file_name().unwrap());
        std::fs::write(&other, b"").unwrap();
        assert!(!WindowsHosts.running(&other).unwrap());
    }
}
