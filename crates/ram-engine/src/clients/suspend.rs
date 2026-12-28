//! Holding a client that was just started frozen for a moment, when the user
//! asked for that. Whatever ends the hold resumes it: the time running out, a
//! close, or the program stopping. One that Windows will not resume stays
//! listed, and is tried again at every scan.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ram_core::error::WatchError;
use ram_core::instance::ProcessKey;
use ram_core::settings::LONGEST_SUSPEND;
use ram_core::traits::{ProcessControl, ProcessSample};

use super::{Clients, lock};

/// The clients that are suspended now. Each leaves it once, resumed or ended.
pub(super) type Frozen = Arc<Mutex<HashMap<ProcessKey, Held>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Held {
    ForTime,
    /// A resume failed, and the user was not told yet.
    Stuck,
    Told,
}

fn thaw(frozen: &Frozen, processes: &dyn ProcessControl, process: ProcessKey) {
    // Locked throughout, so that a timer and a close cannot both resume.
    let mut frozen = lock(frozen);
    let Some(held) = frozen.get_mut(&process) else {
        return;
    };
    match processes.resume(process) {
        // One that was closed meanwhile has nothing to resume.
        Ok(()) | Err(WatchError::Gone) => {
            frozen.remove(&process);
        }
        Err(error) => {
            if *held == Held::ForTime {
                *held = Held::Stuck;
                tracing::warn!(%error, "a suspended client was not resumed");
            }
        }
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
        if time.is_zero() || lock(&self.frozen).contains_key(&process) {
            return;
        }
        lock(&self.frozen).insert(process, Held::ForTime);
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

    /// Tries the failed resumes again. `true` when one has failed that the
    /// user has not heard of.
    pub(crate) fn retry_thaw(&self) -> bool {
        let failed: Vec<ProcessKey> = lock(&self.frozen)
            .iter()
            .filter(|(_, held)| **held != Held::ForTime)
            .map(|(process, _)| *process)
            .collect();
        for process in failed {
            self.thaw(process);
        }
        let mut news = false;
        for held in lock(&self.frozen).values_mut() {
            if *held == Held::Stuck {
                *held = Held::Told;
                news = true;
            }
        }
        news
    }

    /// A client that is frozen on purpose is not one that hangs.
    pub(super) fn excuse_frozen(&self, samples: &mut [ProcessSample]) {
        let frozen = lock(&self.frozen);
        for sample in samples.iter_mut().filter(|s| frozen.contains_key(&s.key)) {
            sample.responding = None;
        }
    }
}
