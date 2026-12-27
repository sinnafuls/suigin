//! Holding Roblox's singleton names from our own process.

use std::os::windows::io::OwnedHandle;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ram_core::LaunchError;
use ram_core::settings::SingletonMode;
use ram_core::traits::SingletonGuard;

use crate::win;

/// Creates mutexes with the names Roblox checks. They are never acquired and
/// nothing of another process is touched.
pub struct NamedObjectGuard {
    event_name: String,
    mutex_name: String,
    held: Mutex<Option<(SingletonMode, Vec<OwnedHandle>)>>,
}

impl NamedObjectGuard {
    pub fn new() -> Self {
        Self::with_names("ROBLOX_singletonEvent", "ROBLOX_singletonMutex")
    }

    fn with_names(event_name: impl Into<String>, mutex_name: impl Into<String>) -> Self {
        Self {
            event_name: event_name.into(),
            mutex_name: mutex_name.into(),
            held: Mutex::new(None),
        }
    }

    fn held(&self) -> MutexGuard<'_, Option<(SingletonMode, Vec<OwnedHandle>)>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for NamedObjectGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl SingletonGuard for NamedObjectGuard {
    /// All of the names or none: a failure also releases an earlier hold.
    fn hold(&self, mode: SingletonMode) -> Result<(), LaunchError> {
        let mut held = self.held();
        if held.as_ref().is_some_and(|(current, _)| *current == mode) {
            return Ok(());
        }
        // Our own handles would otherwise count as taken names.
        *held = None;
        let names: &[&String] = match mode {
            SingletonMode::EventName => &[&self.event_name],
            SingletonMode::MutexName => &[&self.mutex_name],
            SingletonMode::Both => &[&self.event_name, &self.mutex_name],
        };
        let handles = names
            .iter()
            .map(|name| {
                win::create_new_mutex(name)
                    .map_err(LaunchError::Spawn)?
                    .ok_or(LaunchError::SingletonHeld)
            })
            .collect::<Result<Vec<_>, _>>()?;
        *held = Some((mode, handles));
        Ok(())
    }

    fn release(&self) {
        *self.held() = None;
    }

    fn is_held(&self) -> bool {
        self.held().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeEnv, spawn_waiting_stub};
    use crate::win::test_support::{create_event, inheritable};
    use uuid::Uuid;

    const MODES: [SingletonMode; 3] = [
        SingletonMode::EventName,
        SingletonMode::MutexName,
        SingletonMode::Both,
    ];

    /// Names unique to one test, never Roblox's.
    fn names() -> (String, String) {
        let id = Uuid::new_v4().simple();
        (
            format!("ram-test-event-{id}"),
            format!("ram-test-mutex-{id}"),
        )
    }

    fn guard(names: &(String, String)) -> NamedObjectGuard {
        NamedObjectGuard::with_names(&names.0, &names.1)
    }

    fn held_by_other(result: Result<(), LaunchError>) -> bool {
        matches!(result, Err(LaunchError::SingletonHeld))
    }

    fn free(name: &str) -> bool {
        win::create_new_mutex(name).unwrap().is_some()
    }

    #[test]
    fn mutexes_conflict_and_drop_releases() {
        for mode in MODES {
            let names = names();
            let first = guard(&names);
            let second = guard(&names);
            first.hold(mode).unwrap();
            first.hold(mode).unwrap();
            assert!(held_by_other(second.hold(mode)));
            assert!(!second.is_held());
            drop(first);
            second.hold(mode).unwrap();
            second.release();
            assert!(!second.is_held());
            assert!(free(&names.0) && free(&names.1));
        }
    }

    #[test]
    fn a_taken_name_of_either_kind_leaves_nothing_held() {
        type Create = fn(&str) -> OwnedHandle;
        let mutex: Create = |name| win::create_new_mutex(name).unwrap().unwrap();
        for create in [mutex, create_event as Create] {
            for taken_event in [true, false] {
                let names = names();
                let (taken, other) = if taken_event {
                    (&names.0, &names.1)
                } else {
                    (&names.1, &names.0)
                };
                let _roblox = create(taken);
                let ours = guard(&names);
                assert!(held_by_other(ours.hold(SingletonMode::Both)));
                assert!(!ours.is_held());
                assert!(free(other), "partial hold");
                let single = if taken_event {
                    SingletonMode::EventName
                } else {
                    SingletonMode::MutexName
                };
                assert!(held_by_other(ours.hold(single)));
            }
        }
    }

    #[test]
    fn changing_mode_swaps_the_names() {
        let names = names();
        let ours = guard(&names);
        ours.hold(SingletonMode::EventName).unwrap();
        ours.hold(SingletonMode::Both).unwrap();
        ours.hold(SingletonMode::MutexName).unwrap();
        assert!(free(&names.0));
        assert!(!free(&names.1));
    }

    #[test]
    fn children_do_not_inherit_the_handles() {
        let names = names();
        let ours = guard(&names);
        ours.hold(SingletonMode::Both).unwrap();
        assert!(
            ours.held()
                .as_ref()
                .unwrap()
                .1
                .iter()
                .all(|h| !inheritable(h))
        );
        let env = FakeEnv::new();
        let child = spawn_waiting_stub(&env);
        ours.release();
        assert!(free(&names.0) && free(&names.1));
        drop(child);
    }
}
