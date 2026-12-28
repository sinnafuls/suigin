//! A multi-instance program of another maker, named by the user. It is looked
//! for while several clients are allowed, and started only when the user asks.
//! Never closed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ram_core::settings::LaunchSettings;
use ram_core::traits::ProcessControl;
use ram_core::{ApiError, Event, Severity};

use super::{Clients, blocking, lock, multi_instance};
use crate::{Engine, EngineError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Helper {
    /// The file is not there, or is not a program.
    Missing,
    Stopped,
    Running,
}

/// A full path to an `.exe` that exists. Scripts would run through a shell.
fn is_program(path: &Path) -> bool {
    let exe = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    exe && path.is_absolute() && path.is_file()
}

async fn look(processes: Arc<dyn ProcessControl>, program: PathBuf) -> Result<Helper, EngineError> {
    blocking(move || {
        if !is_program(&program) {
            return Ok(Helper::Missing);
        }
        processes.runs(&program).map(|runs| {
            if runs {
                Helper::Running
            } else {
                Helper::Stopped
            }
        })
    })
    .await?
    .map_err(Into::into)
}

impl Engine {
    /// What the last scan saw. `None` while there is no helper to look for, or
    /// before the first look.
    pub fn helper(&self) -> Option<Helper> {
        lock(&self.clients.as_ref()?.helper).seen
    }

    /// Starts the helper the user chose, unless it runs already.
    pub async fn start_helper(&self) -> Result<(), EngineError> {
        let clients = self.clients()?;
        let program = self.settings()?.launch.multi_instance_helper;
        let refused = |why| EngineError::from(ApiError::InvalidInput(why));
        let program = program.ok_or_else(|| refused("No helper program is chosen."))?;
        match look(Arc::clone(&clients.processes), program.clone()).await? {
            Helper::Missing => return Err(refused("The chosen helper program is not there.")),
            Helper::Running => {}
            Helper::Stopped => {
                let processes = Arc::clone(&clients.processes);
                blocking(move || processes.start(&program)).await??;
            }
        }
        lock(&clients.helper).seen = Some(Helper::Running);
        Ok(())
    }

    /// Says once when the helper is not running, until it has run again.
    pub(super) async fn tend_helper(&self, clients: &Clients, settings: &LaunchSettings) {
        let program = settings.multi_instance_helper.clone();
        let Some(program) = program.filter(|_| multi_instance(settings)) else {
            *lock(&clients.helper) = State::default();
            return;
        };
        let seen = match look(Arc::clone(&clients.processes), program).await {
            Ok(seen) => seen,
            Err(error) => {
                tracing::debug!(%error, "the helper program could not be looked for");
                return;
            }
        };
        let (message, next_step) = {
            let mut state = lock(&clients.helper);
            state.seen = Some(seen);
            let words = match seen {
                Helper::Running => {
                    state.said = false;
                    return;
                }
                Helper::Stopped => (
                    "The multi-instance helper is not running.",
                    "Start it under Settings, Multi-instance.",
                ),
                Helper::Missing => (
                    "The multi-instance helper program is not there.",
                    "Choose it again under Settings, Multi-instance.",
                ),
            };
            if std::mem::replace(&mut state.said, true) {
                return;
            }
            words
        };
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message: message.to_owned(),
            next_step: Some(next_step.to_owned()),
        });
    }
}

#[derive(Default)]
pub(super) struct State {
    seen: Option<Helper>,
    said: bool,
}
