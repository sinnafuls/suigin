//! Starting, watching and closing clients.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use ram_core::instance::{InstanceSnapshot, ProcessKey};
use ram_core::settings::{LaunchSettings, RecentGame};
use ram_core::traits::{
    ClientLauncher, LaunchRequest, ProcessControl, ProcessSample, SingletonGuard,
};
use ram_core::{
    AccountId, ApiError, BrowserTrackerId, Event, JoinTarget, LaunchError, SessionHealth, Severity,
    WatchError,
};
use ram_launch::queue::{LaunchQueue, Progress};
use ram_watch::logs::{LogSnapshot, LogTracker};
use time::OffsetDateTime;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::watch::{Scan, Watch, Watched};
use crate::{Engine, EngineError, store};

const SHORTEST_SCAN: Duration = Duration::from_millis(500);

/// Access to clients on this PC.
pub struct ClientParts {
    pub launcher: Arc<dyn ClientLauncher>,
    pub guard: Arc<dyn SingletonGuard>,
    pub processes: Arc<dyn ProcessControl>,
    /// Where clients write their logs.
    pub log_folder: PathBuf,
}

pub(crate) struct Clients {
    launcher: Arc<dyn ClientLauncher>,
    guard: Arc<dyn SingletonGuard>,
    processes: Arc<dyn ProcessControl>,
    logs: Arc<Mutex<LogTracker>>,
    queue: LaunchQueue,
    watch: Mutex<Watch>,
    /// The settings last handed to the parts above.
    applied: Mutex<Option<LaunchSettings>>,
}

/// Both the switch and the accepted risk notice are needed.
pub(crate) fn multi_instance(settings: &LaunchSettings) -> bool {
    settings.multi_instance && settings.multi_instance_risk_accepted
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Quiet hours need local time. UTC when Windows does not give the offset.
fn now_local() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, EngineError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| EngineError::TaskFailed)
}

fn look(
    processes: &dyn ProcessControl,
    logs: &Mutex<LogTracker>,
    known: &[ProcessKey],
) -> Result<(Vec<ProcessSample>, Vec<LogSnapshot>), WatchError> {
    let samples = processes.list()?;
    let running = samples.iter().map(|sample| sample.key);
    let oldest = running
        .chain(known.iter().copied())
        .map(ram_watch::process_started_at)
        .min();
    let logs = match oldest {
        Some(oldest) => lock(logs).poll(oldest)?,
        None => Vec::new(),
    };
    Ok((samples, logs))
}

impl Clients {
    pub fn new(parts: ClientParts, events: broadcast::Sender<Event>) -> Self {
        let defaults = LaunchSettings::default();
        let sink = Arc::new(move |event| {
            let _ = events.send(event);
        });
        Self {
            launcher: parts.launcher,
            guard: parts.guard,
            processes: parts.processes,
            logs: Arc::new(Mutex::new(LogTracker::new(parts.log_folder))),
            queue: LaunchQueue::new(defaults.delay, defaults.max_delay, sink),
            watch: Mutex::new(Watch::new(OffsetDateTime::now_utc())),
            applied: Mutex::new(None),
        }
    }

    /// Hands changed settings on. The error is about multi-instance: its lock
    /// is taken as early as possible, because no client may run before that.
    pub fn apply(&self, settings: &LaunchSettings) -> Result<(), LaunchError> {
        let mut applied = lock(&self.applied);
        if applied.as_ref() == Some(settings) {
            return Ok(());
        }
        let same_mode = applied
            .as_ref()
            .is_some_and(|old| old.singleton_mode == settings.singleton_mode);
        *applied = Some(settings.clone());
        self.launcher.configure(settings);
        self.queue.set_delays(settings.delay, settings.max_delay);
        if !multi_instance(settings) {
            self.guard.release();
            return Ok(());
        }
        if !same_mode {
            self.guard.release();
        }
        self.hold(settings)
    }

    fn hold(&self, settings: &LaunchSettings) -> Result<(), LaunchError> {
        if self.guard.is_held() {
            Ok(())
        } else {
            self.guard.hold(settings.singleton_mode)
        }
    }

    async fn close(&self, process: ProcessKey) -> Result<(), EngineError> {
        lock(&self.watch).expect_exit(process);
        let processes = Arc::clone(&self.processes);
        match blocking(move || processes.close(process)).await? {
            Ok(()) | Err(WatchError::Gone) => Ok(()),
            Err(error) => {
                lock(&self.watch).still_running(process);
                Err(error.into())
            }
        }
    }
}

impl Engine {
    fn clients(&self) -> Result<&Clients, EngineError> {
        self.clients
            .as_ref()
            .ok_or_else(|| LaunchError::Unsupported("clients cannot be started from here").into())
    }

    /// Queues launches and returns how many were accepted. An account that is
    /// already waiting is not queued twice. Progress arrives as events.
    pub fn launch(
        self: &Arc<Self>,
        jobs: Vec<(AccountId, JoinTarget)>,
    ) -> Result<usize, EngineError> {
        let clients = self.clients()?;
        if jobs.len() > 1 && !multi_instance(&self.settings()?.launch) {
            return Err(LaunchError::Unsupported(
                "starting several accounts at once needs multi-instance, which is off",
            )
            .into());
        }
        let mut accepted = 0;
        for (account, target) in jobs {
            lock(&clients.watch).forget_failures(account);
            accepted += usize::from(self.enqueue(clients, account, target, false));
        }
        Ok(accepted)
    }

    fn enqueue(
        self: &Arc<Self>,
        clients: &Clients,
        account: AccountId,
        target: JoinTarget,
        automatic: bool,
    ) -> bool {
        let engine = Arc::downgrade(self);
        clients.queue.enqueue(account, move |progress| {
            let (engine, target) = (Weak::clone(&engine), target.clone());
            async move {
                let engine = engine.upgrade().ok_or(LaunchError::Cancelled)?;
                engine.start_client(target, automatic, progress).await
            }
        })
    }

    async fn start_client(
        self: &Arc<Self>,
        target: JoinTarget,
        automatic: bool,
        progress: Progress,
    ) -> Result<Option<ProcessKey>, LaunchError> {
        let account = progress.account();
        let clients = self.clients.as_ref().ok_or(LaunchError::Cancelled)?;
        let result = self
            .try_start(clients, target, automatic, &progress)
            .await
            .map_err(|error| match error {
                EngineError::Api(error) => error.into(),
                EngineError::Launch(error) => error,
                // The account was removed while it waited.
                _ => LaunchError::Cancelled,
            });
        if let Err(error) = &result {
            if automatic && !matches!(error, LaunchError::Cancelled) {
                lock(&clients.watch).relaunch_failed(account, now_local());
            }
            if matches!(error, LaunchError::Api(ApiError::SessionExpired)) {
                self.emit(Event::Health {
                    account,
                    health: SessionHealth::Expired,
                });
            }
        }
        result
    }

    async fn try_start(
        self: &Arc<Self>,
        clients: &Clients,
        target: JoinTarget,
        automatic: bool,
        progress: &Progress,
    ) -> Result<Option<ProcessKey>, EngineError> {
        let id = progress.account();
        let settings = self.settings()?.launch;
        let multi = multi_instance(&settings);
        if multi {
            clients.hold(&settings)?;
        }
        let who = self.store.credential(id)?;
        let resolved = self.api.resolve_target(&who, target.clone()).await?;
        if automatic || settings.close_previous_instance {
            let old = lock(&clients.watch).replaceable(id);
            for process in old {
                if let Err(error) = clients.close(process).await {
                    tracing::warn!(account = %id, %error, "the previous client stayed open");
                }
            }
        }
        // Read again: the cookie may have been replaced meanwhile. The ticket
        // comes last because it is short-lived.
        let who = self.store.credential(id)?;
        let ticket = self.api.auth_ticket(&who).await?;
        let (fps_cap, priority) = self
            .store
            .read(|data| store::find(data, id).map(|r| (r.account.fps_cap, r.account.priority)))?
            .ok_or(EngineError::NoSuchAccount)?;
        // Twelve digits at most, like the website's.
        let tracker = BrowserTrackerId((Uuid::new_v4().as_u128() % 1_000_000_000_000) as u64);

        lock(&clients.watch).starting(id, tracker, target.clone());
        progress.starting();
        let request = LaunchRequest {
            account: id,
            target: resolved,
            ticket,
            tracker,
            fps_cap,
            priority,
        };
        let process = clients.launcher.launch(request).await?;
        // No await from here on: a cancelled launch must not lose its client.
        lock(&clients.watch).started(id, tracker, process, !multi);
        let engine = Arc::clone(self);
        tokio::spawn(async move { engine.record_launch(id, tracker, &target).await });
        Ok(process)
    }

    async fn record_launch(&self, id: AccountId, tracker: BrowserTrackerId, target: &JoinTarget) {
        let place = match target {
            JoinTarget::Place { place }
            | JoinTarget::Server { place, .. }
            | JoinTarget::PrivateServer { place, .. } => Some(*place),
            JoinTarget::FollowUser { .. } => None,
        };
        let game = match place {
            Some(place) => {
                let who = self.store.credential(id).ok();
                let game = self.api.game(who.as_ref(), place).await;
                let name = game.map_or_else(|_| format!("Place {place}"), |game| game.name);
                Some(RecentGame {
                    place,
                    name,
                    played_at: Some(OffsetDateTime::now_utc()),
                })
            }
            None => None,
        };
        let saved = self
            .change(|data| {
                if let Some(record) = store::find_mut(data, id) {
                    record.account.last_used = Some(OffsetDateTime::now_utc());
                    record.account.browser_tracker_id = Some(tracker);
                }
                if let Some(game) = game {
                    data.recent.retain(|have| have.place != game.place);
                    data.recent.insert(0, game);
                    data.recent.truncate(data.settings.general.max_recent_games);
                }
            })
            .await;
        if let Err(error) = saved {
            self.warn(Severity::Error, &error);
        }
    }

    // --------------------------------------------------------------- queue

    pub fn set_queue_paused(&self, paused: bool) -> Result<(), EngineError> {
        let queue = &self.clients()?.queue;
        if paused {
            queue.pause();
        } else {
            queue.resume();
        }
        Ok(())
    }

    /// `false` when the account is neither waiting nor being launched.
    pub fn cancel_launch(&self, account: AccountId) -> Result<bool, EngineError> {
        Ok(self.clients()?.queue.cancel(account))
    }

    pub fn cancel_all_launches(&self) -> Result<(), EngineError> {
        self.clients()?.queue.cancel_all();
        Ok(())
    }

    pub fn retry_failed_launches(&self) -> Result<usize, EngineError> {
        Ok(self.clients()?.queue.retry_failed())
    }

    // ------------------------------------------------------------- running

    /// Clients as of the last scan, oldest first.
    pub fn instances(&self) -> Result<Vec<InstanceSnapshot>, EngineError> {
        Ok(lock(&self.clients()?.watch).snapshots())
    }

    /// Closes a client because the user asked. It is not relaunched.
    pub async fn close_client(&self, process: ProcessKey) -> Result<(), EngineError> {
        let clients = self.clients()?;
        let account = {
            let mut watch = lock(&clients.watch);
            let account = watch.account_of(process);
            if let Some(account) = account {
                watch.forget_failures(account);
            }
            account
        };
        if let Some(account) = account {
            clients.queue.cancel(account);
        }
        clients.close(process).await
    }

    pub(crate) async fn scan(self: &Arc<Self>, now: OffsetDateTime) -> Result<(), EngineError> {
        let clients = self.clients()?;
        let known = lock(&clients.watch).known();
        let (processes, logs) = (Arc::clone(&clients.processes), Arc::clone(&clients.logs));
        let asked = known.clone();
        let (samples, logs) = blocking(move || look(&*processes, &logs, &asked)).await??;
        let scan = Scan {
            known,
            samples,
            logs,
        };
        let (settings, accounts) = self.store.read(|data| {
            let watched = data.accounts.iter().map(|record| Watched {
                id: record.account.id,
                policy: record.account.relaunch.clone(),
                tracker: record.account.browser_tracker_id,
            });
            (data.settings.clone(), watched.collect::<Vec<_>>())
        })?;
        let plan = lock(&clients.watch).apply(&scan, &settings, &accounts, now);
        for event in plan.events {
            self.emit(event);
        }
        for process in plan.close {
            if let Err(error) = clients.close(process).await {
                self.warn(Severity::Warning, &error);
            }
        }
        for (account, target) in plan.relaunch {
            self.enqueue(clients, account, target, true);
        }
        Ok(())
    }
}

/// Scans until the engine is dropped.
pub(crate) async fn watch_clients(engine: Weak<Engine>) {
    loop {
        let interval = match engine.upgrade() {
            Some(engine) => engine
                .settings()
                .map_or(SHORTEST_SCAN, |s| s.watch.scan_interval),
            None => return,
        };
        tokio::time::sleep(interval.max(SHORTEST_SCAN)).await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        match engine.scan(now_local()).await {
            Ok(()) | Err(EngineError::Locked) => {}
            Err(error) => tracing::warn!(%error, "clients could not be checked"),
        }
    }
}
