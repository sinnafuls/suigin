//! The opt-in memory check: looks in tracked clients for a few exact messages
//! and closes the one that shows one. It never starts anything.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use ram_core::history::{ClosedFor, HistoryKind};
use ram_core::instance::ProcessKey;
use ram_core::memory::{Marker, MemoryScanner, usable_messages};
use ram_core::settings::{MemoryScanSettings, Settings};
use ram_core::{AccountId, Event, Severity, StateKind, WatchError};

use super::{Clients, blocking, lock};
use crate::health::Verdict;
use crate::{Engine, EngineError};

/// Clients read in one pass. With more, the next pass takes the others.
const MOST_CLIENTS: usize = 16;

#[derive(Default)]
pub(crate) struct State {
    scanner: OnceLock<Arc<dyn MemoryScanner>>,
    seen: Mutex<Seen>,
    /// The scan in progress, to stop it.
    reading: Mutex<Option<(ProcessKey, Arc<AtomicBool>)>>,
    /// A refusal to read is said once.
    refused: AtomicBool,
    /// One pass at a time.
    pass: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Seen {
    /// Where each client's next scan goes on.
    cursors: HashMap<ProcessKey, u64>,
    /// Clients that showed a marker: acted on once, never read again.
    handled: HashSet<ProcessKey>,
    /// Where the next pass starts.
    turn: usize,
}

impl Clients {
    /// Stops the scan in progress, of `only` this client or of any.
    pub(super) fn stop_reading(&self, only: Option<ProcessKey>) {
        if let Some((process, wanted)) = &*lock(&self.memory.reading)
            && only.is_none_or(|key| key == *process)
        {
            wanted.store(false, Ordering::SeqCst);
        }
    }
}

impl Engine {
    /// Gives the engine the means to read clients, and reads them while the
    /// setting is on. Without this the setting does nothing. Call once, inside
    /// a tokio runtime.
    pub fn scan_memory_with(self: &Arc<Self>, scanner: Arc<dyn MemoryScanner>) {
        if self.set_scanner(scanner) {
            tokio::spawn(keep_scanning(Arc::downgrade(self)));
        }
    }

    pub(crate) fn set_scanner(&self, scanner: Arc<dyn MemoryScanner>) -> bool {
        let clients = self.clients.as_ref();
        clients.is_some_and(|clients| clients.memory.scanner.set(scanner).is_ok())
    }

    /// Stops a scan in progress when the setting no longer asks for it.
    pub(crate) fn heed_memory_setting(&self, settings: &Settings) {
        if let Some(clients) = &self.clients
            && !settings.memory.on()
        {
            clients.stop_reading(None);
        }
    }

    fn memory_settings(&self) -> Result<Option<MemoryScanSettings>, EngineError> {
        let settings = self.settings()?.memory;
        Ok(settings.on().then_some(settings))
    }

    /// One look at the clients Suigin knows the account of.
    pub(crate) async fn scan_memory(self: &Arc<Self>) -> Result<(), EngineError> {
        let clients = self.clients()?;
        let Some(scanner) = clients.memory.scanner.get() else {
            return Ok(());
        };
        let _pass = clients.memory.pass.lock().await;
        let Some(how) = self.memory_settings()? else {
            return Ok(());
        };
        let messages = Arc::new(usable_messages(&how.messages));
        let left_out = self.memory_left_out()?;
        let mut tracked = lock(&clients.watch).tracked();
        tracked.sort_by_key(|client| (client.process.started, client.process.pid));
        let targets: Vec<(ProcessKey, AccountId)> = {
            let mut seen = lock(&clients.memory.seen);
            let alive: HashSet<_> = tracked.iter().map(|c| c.process).collect();
            seen.cursors.retain(|key, _| alive.contains(key));
            // A client being closed leaves the list, so it stays noted while
            // it runs.
            let watch = lock(&clients.watch);
            seen.handled.retain(|key| watch.known().contains(key));
            drop(watch);
            let known = tracked.iter().filter_map(|c| Some((c.process, c.account?)));
            let mut targets: Vec<_> = known
                .filter(|t| !seen.handled.contains(&t.0) && !left_out.contains(&t.1))
                .collect();
            if targets.len() > MOST_CLIENTS {
                let start = seen.turn % targets.len();
                targets.rotate_left(start);
                targets.truncate(MOST_CLIENTS);
                seen.turn = start + MOST_CLIENTS;
            }
            targets
        };
        for (process, account) in targets {
            // Turned off, left out, or closed, since the pass began.
            if self.memory_settings()?.is_none()
                || self.memory_left_out()?.contains(&account)
                || lock(&clients.watch).account_of(process) != Some(account)
            {
                continue;
            }
            let wanted = Arc::new(AtomicBool::new(true));
            *lock(&clients.memory.reading) = Some((process, Arc::clone(&wanted)));
            let from = lock(&clients.memory.seen).cursors.get(&process).copied();
            let (scanner, messages, asked) = (
                Arc::clone(scanner),
                Arc::clone(&messages),
                Arc::clone(&wanted),
            );
            let read =
                blocking(move || scanner.scan(process, &messages, from.unwrap_or(0), &asked)).await;
            *lock(&clients.memory.reading) = None;
            let found = match read? {
                Ok(result) => {
                    lock(&clients.memory.seen)
                        .cursors
                        .insert(process, result.next);
                    result.found
                }
                Err(WatchError::Gone) => None,
                Err(error) => {
                    self.say_unread(clients, &error);
                    None
                }
            };
            if let Some(marker) = found
                && wanted.load(Ordering::SeqCst)
                && self.memory_settings()?.is_some()
                && !self.memory_left_out()?.contains(&account)
                && lock(&clients.watch).account_of(process) == Some(account)
            {
                self.act_on_marker(clients, process, account, marker).await;
            }
        }
        Ok(())
    }

    /// The accounts whose clients are never read.
    fn memory_left_out(&self) -> Result<HashSet<AccountId>, EngineError> {
        self.store.read(|data| {
            let accounts = data.accounts.iter().map(|record| &record.account);
            let left_out = accounts.filter(|a| a.watch.skip_memory_scan || a.protected);
            left_out.map(|a| a.id).collect()
        })
    }

    fn say_unread(&self, clients: &Clients, error: &WatchError) {
        if clients.memory.refused.swap(true, Ordering::SeqCst) {
            return;
        }
        tracing::warn!(%error, "a client's memory could not be read");
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message: "Windows did not let Suigin read a client, so it was not checked.".to_owned(),
            next_step: Some("Messages in that client go unnoticed. This is said once.".to_owned()),
        });
    }

    /// Closes the client, notes what it showed and ends its group's schedule.
    /// Nothing is started afterwards.
    async fn act_on_marker(
        self: &Arc<Self>,
        clients: &Clients,
        process: ProcessKey,
        account: AccountId,
        marker: Marker,
    ) {
        lock(&clients.memory.seen).handled.insert(process);
        {
            let mut watch = lock(&clients.watch);
            watch.expect_exit(process);
            watch.forget_failures(account);
        }
        clients.queue.cancel(account);
        let (why, fault) = match marker {
            Marker::Banned => (
                "its client showed a ban message",
                Some((StateKind::Moderated, "The client showed a ban message.")),
            ),
            Marker::Challenge => (
                "its client showed a security check",
                Some((
                    StateKind::NeedsSecurityCheck,
                    "The client showed a security check.",
                )),
            ),
            Marker::Custom => ("its client showed one of your error messages", None),
        };
        // Before the state changes and the client goes, so that no switch
        // starts another account in between.
        self.stop_schedules_of(account, why).await;
        if let Some((kind, reason)) = fault {
            let used = self.store.credential(account).ok().map(|who| who.cookie);
            let fault = Verdict::Fault(kind, reason.to_owned());
            self.judge_and_save(account, used.as_ref(), fault).await;
        }
        self.emit(Event::MemoryMarker { account, marker });
        let name = self.public_name(account);
        match clients.close(process).await {
            Ok(()) => {
                let rule = match marker {
                    Marker::Banned => ClosedFor::BanMessage,
                    Marker::Challenge => ClosedFor::SecurityMessage,
                    Marker::Custom => ClosedFor::ErrorMessage,
                };
                self.note(account, HistoryKind::WatcherClosed { rule });
                self.emit(Event::Notice {
                    severity: Severity::Warning,
                    message: format!("{name} was closed: {why}."),
                    next_step: Some("Check the account. It was not started again.".to_owned()),
                });
            }
            Err(error) => {
                self.warn(Severity::Error, &error);
                self.emit(Event::Notice {
                    severity: Severity::Error,
                    message: format!("{name} could not be closed although {why}."),
                    next_step: Some("Close that client yourself.".to_owned()),
                });
            }
        }
    }
}

/// Reads until the engine is dropped. Asleep while the setting is off.
async fn keep_scanning(engine: Weak<Engine>) {
    loop {
        let interval = match engine.upgrade() {
            Some(engine) => engine
                .settings()
                .map_or(MemoryScanSettings::default().interval, |s| {
                    s.memory.interval
                }),
            None => return,
        };
        tokio::time::sleep(interval.max(MemoryScanSettings::SHORTEST_INTERVAL)).await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        match engine.scan_memory().await {
            Ok(()) | Err(EngineError::Locked) => {}
            Err(error) => tracing::warn!(%error, "client memory could not be checked"),
        }
    }
}
