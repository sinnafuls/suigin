//! The activity history. Entries are staged in memory and written with the
//! next save, at close, or after [`KEPT_FOR`] at the latest. None of these
//! writes takes a backup of its own, so the history never pushes one out.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use ram_core::history::{HistoryEntry, HistoryKind};
use ram_core::instance::{ConnectionState, ProcessKey, RelaunchStatus};
use ram_core::{AccountId, Event, Severity};
use ram_watch::logs::CLIENT_LEFT;
use tokio::sync::broadcast;

use crate::notify_more::Happened;
use crate::{Engine, EngineError};

/// The longest an entry waits in memory while clients are watched.
const KEPT_FOR: Duration = Duration::from_secs(5 * 60);

pub(crate) struct State {
    inner: Mutex<Inner>,
    /// For the notifications, whether or not a history is kept.
    pub(crate) happened: broadcast::Sender<Happened>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            happened: broadcast::Sender::new(256),
        }
    }
}

#[derive(Default)]
struct Inner {
    /// Since when something is not written yet, in steady time.
    unsaved: Option<Duration>,
    /// Clients whose loss is noted.
    lost: HashSet<ProcessKey>,
}

impl State {
    fn held(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Engine {
    /// Newest first.
    pub fn history(&self) -> Result<Vec<HistoryEntry>, EngineError> {
        let now = self.clock.wall();
        self.store.read(|data| {
            let mut history = data.history.clone();
            history.prune(now);
            history.newest_first().copied().collect()
        })
    }

    /// Older backups still hold what they held.
    pub async fn clear_history(&self) -> Result<(), EngineError> {
        self.store.stage_progress(|data| {
            let any = !data.history.is_empty();
            data.history.clear();
            any
        });
        self.history_state.held().unsaved = None;
        let saved = self.store.save().await;
        self.emit(Event::DataChanged);
        saved
    }

    /// Something happened. Does nothing while locked.
    pub(crate) fn note(&self, account: impl Into<Option<AccountId>>, kind: HistoryKind) {
        let account = account.into();
        // Nobody may be listening.
        let _ = self
            .history_state
            .happened
            .send(Happened::Noted(account, kind));
        let now = self.clock.wall();
        let mut noted = false;
        self.store.stage_progress(|data| {
            noted = data.settings.general.keep_history
                && data.history.record(HistoryEntry {
                    at: now,
                    account,
                    kind,
                });
            noted
        });
        if noted {
            let steady = self.clock.steady();
            self.history_state.held().unsaved.get_or_insert(steady);
        }
    }

    /// What a scan of the clients saw.
    pub(crate) fn note_seen(&self, events: &[Event]) {
        for event in events {
            match event {
                Event::Instance { instance } => {
                    let Some(account) = instance.account else {
                        continue;
                    };
                    let kind = match instance.connection {
                        ConnectionState::InGame => {
                            self.history_state.held().lost.remove(&instance.process);
                            continue;
                        }
                        ConnectionState::Disconnected { code, .. } if code != Some(CLIENT_LEFT) => {
                            HistoryKind::Disconnected { code }
                        }
                        ConnectionState::Exited { crashed: true } => HistoryKind::Crashed,
                        _ => continue,
                    };
                    if self.history_state.held().lost.insert(instance.process) {
                        self.note(account, kind);
                    }
                }
                Event::InstanceGone { process, .. } => {
                    self.history_state.held().lost.remove(process);
                }
                Event::Relaunch {
                    account,
                    status: Some(RelaunchStatus::GaveUp { attempts }),
                } => {
                    let attempts = *attempts;
                    self.note(*account, HistoryKind::RejoinGaveUp { attempts });
                }
                _ => {}
            }
        }
    }

    /// Writes entries that have waited long enough.
    pub(crate) async fn save_history_if_due(&self) {
        let now = self.clock.steady();
        {
            let mut state = self.history_state.held();
            let due = |since| now.saturating_sub(since) >= KEPT_FOR;
            if !state.unsaved.is_some_and(due) {
                return;
            }
            state.unsaved = None;
        }
        if let Err(error) = self.store.save().await {
            self.history_state.held().unsaved.get_or_insert(now);
            self.warn(Severity::Warning, &error);
        }
    }
}
