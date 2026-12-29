//! Asks Windows to stay awake while a client runs, a timed switch is on or
//! launches wait, and takes it back when none of that is so.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ram_core::instance::RelaunchStatus;
use ram_core::power::{PowerControl, Wake};
use ram_core::{Event, Severity};

use crate::Engine;

#[derive(Default)]
pub(crate) struct State {
    control: OnceLock<Arc<dyn PowerControl>>,
    asked: Mutex<Asked>,
}

#[derive(Default)]
struct Asked {
    wake: Wake,
    said_failed: bool,
}

impl Engine {
    /// Given once, at start.
    pub fn stay_awake_with(&self, control: Arc<dyn PowerControl>) {
        let _ = self.power_state.control.set(control);
    }

    /// Asks only when the answer differs from last time.
    pub(crate) fn want_awake(&self, busy: bool) {
        let Some(control) = self.power_state.control.get() else {
            return;
        };
        let settings = self.settings().map(|s| s.power).unwrap_or_default();
        let wake = match (busy && settings.on(), settings.keep_screen_on) {
            (false, _) => Wake::Released,
            (true, false) => Wake::System,
            (true, true) => Wake::SystemAndScreen,
        };
        let mut asked = self
            .power_state
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if asked.wake == wake {
            return;
        }
        // A refused one is asked for again at the next scan.
        if control.keep(wake) {
            asked.wake = wake;
            return;
        }
        if std::mem::replace(&mut asked.said_failed, true) {
            return;
        }
        drop(asked);
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message: "Windows did not take the request to stay awake.".to_owned(),
            next_step: Some("Check the sleep settings of Windows. This is said once.".to_owned()),
        });
    }

    /// Whether anything needs the PC, apart from a client that runs.
    pub(crate) fn work_waits(&self) -> bool {
        let switching = self.schedules().is_ok_and(|s| {
            let mut switches = s.switches.iter();
            switches.any(|s| s.enabled && s.stopped.is_none())
        });
        let queued = self
            .launch_stages()
            .is_ok_and(|stages| stages.values().any(|s| !s.is_final()));
        let relaunching = self.relaunches().is_ok_and(|all| {
            let mut all = all.into_iter();
            all.any(|(_, status)| !matches!(status, RelaunchStatus::GaveUp { .. }))
        });
        switching || queued || relaunching
    }
}
