//! [`ClientTuning`] for Roblox clients on this PC.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;

use ram_core::error::WatchError;
use ram_core::instance::ProcessKey;
use ram_core::tuning::{AudioSession, ClientTuning, Cpu};

use crate::processes::{main_window, open, watch_error};
use crate::win::Access;
use crate::win::tuning as win;

/// More than the versions of Roblox that are ever installed at once.
const MOST_APPS: usize = 16;

/// Changes nothing by itself: the engine asks, as the settings say.
pub struct WindowsTuning {
    /// What Windows may remember as muted by us, one per line.
    muted: PathBuf,
}

impl WindowsTuning {
    pub fn new(data_folder: &std::path::Path) -> Self {
        Self {
            muted: data_folder.join("muted-apps"),
        }
    }
}

fn audio_error(error: windows::core::Error) -> WatchError {
    WatchError::Os(io::Error::other(error.message()))
}

impl ClientTuning for WindowsTuning {
    fn cpus(&self) -> Result<Vec<Cpu>, WatchError> {
        win::cpus().map_err(watch_error)
    }

    fn limit_cpus(&self, process: ProcessKey, ids: &[u32]) -> Result<(), WatchError> {
        let process = open(process, Access::SetLimited)?;
        win::set_cpu_sets(&process, ids).map_err(watch_error)
    }

    fn audio(&self, pids: &[u32]) -> Result<Vec<AudioSession>, WatchError> {
        win::audio(pids).map_err(audio_error)
    }

    fn set_mute(&self, session: &AudioSession, muted: bool) -> Result<(), WatchError> {
        win::set_mute(session, muted).map_err(audio_error)
    }

    fn muted_apps(&self) -> HashSet<String> {
        let saved = std::fs::read_to_string(&self.muted).unwrap_or_default();
        saved.lines().take(MOST_APPS).map(str::to_owned).collect()
    }

    fn remember_muted(&self, apps: &HashSet<String>) {
        let written = if apps.is_empty() {
            std::fs::remove_file(&self.muted).or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            })
        } else {
            let text: Vec<_> = apps.iter().take(MOST_APPS).cloned().collect();
            std::fs::write(&self.muted, text.join("\n"))
        };
        if let Err(error) = written {
            tracing::warn!(%error, "the muted clients could not be noted");
        }
    }

    fn window_buttons(&self, process: ProcessKey, shown: bool) -> Result<bool, WatchError> {
        let window = main_window(process)?;
        win::set_window_buttons(window.hwnd(), shown).map_err(watch_error)
    }

    fn set_title(&self, process: ProcessKey, title: &str) -> Result<(), WatchError> {
        let window = main_window(process)?;
        if window.is_hung() {
            return Err(WatchError::Os(io::Error::other(
                "the window is not responding",
            )));
        }
        win::set_title(window.hwnd(), title).map_err(watch_error)
    }

    fn foreground(&self) -> Option<u32> {
        win::foreground()
    }

    fn pc_times(&self) -> Result<(u64, u64), WatchError> {
        win::pc_times().map_err(watch_error)
    }
}

#[cfg(test)]
#[path = "tuning_tests.rs"]
mod tests;
