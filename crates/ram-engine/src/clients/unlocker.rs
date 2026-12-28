//! An FPS unlocker of another maker, named by the user. While clients run it is
//! started if it is not running: once, with no arguments, from its own folder.
//! It is never told anything and never closed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ram_core::settings::UnlockerSettings;
use ram_core::traits::ProcessControl;
use ram_core::{Event, Severity};
use ram_watch::workspace;

use super::{Clients, blocking, lock};
use crate::{Engine, EngineError};

/// Between two looks for the program.
pub(crate) const LOOK_EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unlocker {
    /// No usable program at the place given.
    Missing,
    /// Windows did not start it.
    Failed,
    /// It was closed after it ran. It is not opened again until all clients
    /// were closed.
    Stopped,
    Running,
}

#[derive(Default)]
pub(super) struct State {
    looked: Option<Duration>,
    /// It ran, or was tried, since a client last started from none.
    had: bool,
    seen: Option<Unlocker>,
    said: bool,
}

/// The program, when the folder is on a disk of this PC and `program` is the
/// name of an `.exe` right inside it, with no link on the way.
fn program(settings: &UnlockerSettings) -> Option<PathBuf> {
    let folder = settings.folder.as_ref()?.to_str()?;
    let folder = Path::new(folder.trim().trim_matches('"'));
    let name = Path::new(settings.program.trim());
    let bare = name.file_name() == Some(name.as_os_str());
    let exe = name
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !bare || !exe || !workspace::is_local(folder) {
        return None;
    }
    let path = folder.join(name);
    (path.is_file() && workspace::inside(folder, &path)).then_some(path)
}

fn look(
    processes: &dyn ProcessControl,
    settings: &UnlockerSettings,
    had: bool,
) -> Option<Unlocker> {
    let Some(path) = program(settings) else {
        return Some(Unlocker::Missing);
    };
    match processes.runs(&path) {
        Ok(true) => Some(Unlocker::Running),
        Ok(false) if had => Some(Unlocker::Stopped),
        Ok(false) => Some(match processes.start(&path) {
            Ok(()) => Unlocker::Running,
            Err(_) => Unlocker::Failed,
        }),
        // Not known to be absent, so nothing is started.
        Err(error) => {
            tracing::debug!(%error, "the FPS unlocker could not be looked for");
            None
        }
    }
}

impl Engine {
    /// What the last look found. `None` while the setting is off, or before the
    /// first look.
    pub fn unlocker(&self) -> Option<Unlocker> {
        lock(&self.clients.as_ref()?.unlocker).seen
    }

    pub(super) async fn tend_unlocker(
        &self,
        clients: &Clients,
        settings: UnlockerSettings,
        any_client: bool,
        steady: Duration,
    ) -> Result<(), EngineError> {
        let had = {
            let mut state = lock(&clients.unlocker);
            if !settings.on() {
                *state = State::default();
                return Ok(());
            }
            if !any_client {
                state.looked = None;
                state.had = false;
                return Ok(());
            }
            if state
                .looked
                .is_some_and(|at| steady.saturating_sub(at) < LOOK_EVERY)
            {
                return Ok(());
            }
            state.looked = Some(steady);
            state.had
        };
        let processes = Arc::clone(&clients.processes);
        let Some(seen) = blocking(move || look(&*processes, &settings, had)).await? else {
            return Ok(());
        };
        let words = {
            let mut state = lock(&clients.unlocker);
            state.seen = Some(seen);
            state.had |= seen != Unlocker::Missing;
            let words = match seen {
                Unlocker::Running => {
                    state.said = false;
                    None
                }
                Unlocker::Stopped => None,
                Unlocker::Missing => Some("The FPS unlocker program is not there."),
                Unlocker::Failed => Some("The FPS unlocker could not be started."),
            };
            words.filter(|_| !std::mem::replace(&mut state.said, true))
        };
        if let Some(message) = words {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: message.to_owned(),
                next_step: Some("Check its folder and name in Settings, Launching.".to_owned()),
            });
        }
        Ok(())
    }
}
