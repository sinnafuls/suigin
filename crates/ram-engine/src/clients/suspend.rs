//! Holding a client that was just started frozen for a moment, when the user
//! asked for that. Whatever ends the hold resumes it: the time running out, a
//! close, or the program stopping.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ram_core::error::WatchError;
use ram_core::instance::ProcessKey;
use ram_core::settings::LONGEST_SUSPEND;
use ram_core::traits::{ProcessControl, ProcessSample};

use super::{Clients, lock};

/// The clients that are suspended now. Each leaves it once, resumed.
pub(super) type Frozen = Arc<Mutex<HashSet<ProcessKey>>>;

fn thaw(frozen: &Frozen, processes: &dyn ProcessControl, process: ProcessKey) {
    if !lock(frozen).remove(&process) {
        return;
    }
    match processes.resume(process) {
        // One that was closed meanwhile has nothing to resume.
        Ok(()) | Err(WatchError::Gone) => {}
        Err(error) => tracing::warn!(%error, "a suspended client was not resumed"),
    }
}

/// Resumes on drop, so that a timer that is thrown away resumes too.
struct Hold {
    frozen: Frozen,
    processes: Arc<dyn ProcessControl>,
    process: ProcessKey,
}

impl Drop for Hold {
    fn drop(&mut self) {
        thaw(&self.frozen, &*self.processes, self.process);
    }
}

impl Clients {
    /// Suspends once, and resumes after `time` of the steady clock.
    pub(super) fn hold_frozen(&self, process: ProcessKey, time: Duration) {
        if time.is_zero() || !lock(&self.frozen).insert(process) {
            return;
        }
        if let Err(error) = self.processes.suspend(process) {
            lock(&self.frozen).remove(&process);
            tracing::warn!(%error, "a client was not suspended");
            return;
        }
        let hold = Hold {
            frozen: Arc::clone(&self.frozen),
            processes: Arc::clone(&self.processes),
            process,
        };
        tokio::spawn(async move {
            tokio::time::sleep(time.min(LONGEST_SUSPEND)).await;
            drop(hold);
        });
    }

    /// Before a close, so that the client can act on being asked.
    pub(super) fn thaw(&self, process: ProcessKey) {
        thaw(&self.frozen, &*self.processes, process);
    }

    /// A client that is frozen on purpose is not one that hangs.
    pub(super) fn excuse_frozen(&self, samples: &mut [ProcessSample]) {
        let frozen = lock(&self.frozen);
        for sample in samples.iter_mut().filter(|s| frozen.contains(&s.key)) {
            sample.responding = None;
        }
    }
}
