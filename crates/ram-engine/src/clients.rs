//! Starting, watching and closing clients.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use ram_core::clock::Now;
use ram_core::history::{ClosedFor, HistoryKind, LaunchFailure};
use ram_core::instance::{InstanceSnapshot, ProcessKey, RelaunchStatus, WatchRules, WindowRect};
use ram_core::roblox::ServerOrder;
use ram_core::settings::{LaunchSettings, RecentGame};
use ram_core::traits::{
    ClientLauncher, LaunchRequest, ProcessControl, ProcessSample, SingletonGuard,
};
use ram_core::tuning::ClientTuning;
use ram_core::{
    AccountId, AccountState, ApiError, BrowserTrackerId, Credential, Event, Explain, JoinTarget,
    LaunchError, LaunchStage, PlaceId, Proof, SecretString, SessionHealth, Severity, StateKind,
    WatchError,
};
use ram_launch::queue::{LaunchQueue, Progress};
use ram_watch::layout::{self, Spread, WindowSeen};
use ram_watch::logs::{LogSnapshot, LogTracker};
use ram_watch::rules::CloseReason;
use time::OffsetDateTime;
use tokio::sync::broadcast;
use uuid::Uuid;

mod arrange;
mod ban;
mod client_path;
mod finished;
mod fit;
pub(crate) mod helper;
mod memory;
mod privacy;
mod rotation;
pub(crate) mod schedules;
pub(crate) mod scripts;
pub(crate) mod server_pick;
mod suspend;
pub(crate) mod unlocker;

use crate::health::Verdict;
use crate::watch::{Goal, Scan, Watch, Watched};
use crate::{Engine, EngineError, store};

mod system;

const SHORTEST_SCAN: Duration = Duration::from_millis(500);
/// Observed in December 2026: after a few sign-ins in a row Roblox refuses the
/// next ones, and accepts about one a minute until it is left alone.
const SIGN_INS_APART: Duration = Duration::from_secs(60);
const SIGN_INS_SLOW_FOR: Duration = Duration::from_secs(10 * 60);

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
    system: Arc<Mutex<system::State>>,
    finished: Mutex<finished::State>,
    /// Where each window was fitted to the screen.
    fitted: Mutex<fit::Fitted>,
    arranging: Mutex<arrange::Pending>,
    aims: Mutex<HashMap<String, server_pick::Aim>>,
    regions: OnceLock<Arc<dyn server_pick::RegionLookup>>,
    rotation: Mutex<rotation::State>,
    said_no_server: AtomicBool,
    /// The chosen client that was reported as unusable.
    said_client_path: Mutex<Option<PathBuf>>,
    bans: Mutex<ban::State>,
    frozen: suspend::Frozen,
    helper: Mutex<helper::State>,
    unlocker: Mutex<unlocker::State>,
    memory: memory::State,
    privacy: Mutex<privacy::State>,
    /// Titles, CPU sets and sound. Without it those settings do nothing.
    tuning: OnceLock<Arc<dyn ClientTuning>>,
}

/// Both the switch and the accepted risk notice are needed.
pub(crate) fn multi_instance(settings: &LaunchSettings) -> bool {
    settings.multi_instance && settings.multi_instance_risk_accepted
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why the account is not started at all.
fn refusal(state: &AccountState) -> Option<LaunchError> {
    match state.kind {
        StateKind::Expired => Some(LaunchError::AccountExpired),
        StateKind::Moderated => Some(LaunchError::AccountModerated),
        _ => None,
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, EngineError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| EngineError::TaskFailed)
}

type Seen = (Vec<ProcessSample>, Vec<LogSnapshot>, Option<u8>);

fn look(
    processes: &dyn ProcessControl,
    logs: &Mutex<LogTracker>,
    known: &[ProcessKey],
    want_load: bool,
) -> Result<Seen, WatchError> {
    let samples = processes.list()?;
    // Unread, no client is closed for it.
    let load = want_load
        .then(|| processes.memory_load())
        .and_then(Result::ok);
    let running = samples.iter().map(|sample| sample.key);
    let oldest = running
        .chain(known.iter().copied())
        .map(ram_watch::process_started_at)
        .min();
    let logs = match oldest {
        Some(oldest) => lock(logs).poll(oldest)?,
        None => Vec::new(),
    };
    Ok((samples, logs, load))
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
            system: Arc::default(),
            finished: Mutex::default(),
            fitted: Mutex::default(),
            arranging: Mutex::default(),
            aims: Mutex::default(),
            regions: OnceLock::new(),
            rotation: Mutex::default(),
            said_no_server: AtomicBool::new(false),
            said_client_path: Mutex::default(),
            bans: Mutex::default(),
            frozen: Arc::default(),
            helper: Mutex::default(),
            unlocker: Mutex::default(),
            memory: Default::default(),
            privacy: Mutex::default(),
            tuning: OnceLock::new(),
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
        self.queue.set_gap(settings.min_launch_gap);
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
        self.end(process, false).await
    }

    /// Ends the process at once, without asking its window: a stop the user
    /// asked for.
    async fn kill(&self, process: ProcessKey) -> Result<(), EngineError> {
        self.end(process, true).await
    }

    async fn end(&self, process: ProcessKey, at_once: bool) -> Result<(), EngineError> {
        lock(&self.watch).expect_exit(process);
        self.stop_reading(Some(process));
        self.thaw(process);
        let processes = Arc::clone(&self.processes);
        let ended = blocking(move || {
            if at_once {
                processes.kill(process)
            } else {
                processes.close(process)
            }
        })
        .await?;
        match ended {
            Ok(()) | Err(WatchError::Gone) => Ok(()),
            Err(error) => {
                lock(&self.watch).still_running(process);
                Err(error.into())
            }
        }
    }
}

fn closed_for(reason: CloseReason) -> ClosedFor {
    match reason {
        CloseReason::AtHome => ClosedFor::AtHome,
        CloseReason::Disconnected { .. } => ClosedFor::Disconnected,
        CloseReason::LowMemory { .. } => ClosedFor::LowMemory,
        CloseReason::WrongTitle => ClosedFor::WrongTitle,
        CloseReason::TooMany { .. } => ClosedFor::TooMany,
        CloseReason::NotResponding => ClosedFor::NotResponding,
        CloseReason::NeverJoined { .. } => ClosedFor::NeverJoined,
        CloseReason::MemoryLoad { .. } => ClosedFor::MemoryLoad,
        CloseReason::TimedClose { .. } => ClosedFor::TimedClose,
        CloseReason::TimedRestart { .. } => ClosedFor::TimedRestart,
    }
}

/// How a launch came to be queued.
#[derive(Clone, Copy)]
struct Start {
    /// A relaunch, not asked for by the user just now.
    automatic: bool,
    /// Its client was closed for a timed restart.
    restart: bool,
    /// Multi-instance was on.
    as_one_of_several: bool,
    /// Started by the timed switch: the account's state can still forbid it.
    switched: bool,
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
        let goal = |target| Goal {
            target,
            window: None,
            group: None,
        };
        self.launch_goals(jobs.into_iter().map(|(id, t)| (id, goal(t))).collect())
    }

    fn launch_goals(self: &Arc<Self>, jobs: Vec<(AccountId, Goal)>) -> Result<usize, EngineError> {
        let clients = self.clients()?;
        let settings = self.settings()?.launch;
        let alone = jobs.len() == 1;
        let (mut ready, mut refused) = (Vec::new(), Vec::new());
        for (account, goal) in jobs {
            match self.refusal_of(account)? {
                // Of several accounts, only the ones that cannot start are
                // left out.
                Some(error) if alone => return Err(error.into()),
                Some(error) => refused.push((account, error)),
                None => ready.push((account, goal)),
            }
        }
        if ready.len() > 1 && !multi_instance(&settings) {
            return Err(LaunchError::NeedsMultiInstance.into());
        }
        for (account, error) in refused {
            let why = LaunchFailure::from(&error);
            let relaunch = false;
            self.note(account, HistoryKind::LaunchFailed { why, relaunch });
            clients.queue.refuse(account, error.explain());
        }
        let mut accepted = 0;
        for (account, goal) in ready {
            lock(&clients.watch).forget_failures(account);
            accepted += usize::from(self.enqueue(clients, account, goal, false, false));
        }
        Ok(accepted)
    }

    /// What is remembered about running clients follows a group's new name.
    pub(crate) fn group_renamed(&self, old: &str, new: &str) {
        if let Some(clients) = &self.clients {
            lock(&clients.watch).rename_group(old, new);
        }
        self.rename_run(old, new);
    }

    fn refusal_of(&self, id: AccountId) -> Result<Option<LaunchError>, EngineError> {
        self.store
            .read(|data| refusal(&store::find(data, id)?.account.state))
    }

    /// Whether the account has a client, or is about to get one.
    pub(crate) fn in_use(&self, id: AccountId) -> bool {
        self.clients
            .as_ref()
            .is_some_and(|clients| clients.queue.knows(id) || lock(&clients.watch).has_client(id))
    }

    fn enqueue(
        self: &Arc<Self>,
        clients: &Clients,
        account: AccountId,
        goal: Goal,
        automatic: bool,
        restart: bool,
    ) -> bool {
        let start = Start {
            automatic,
            restart,
            // Unknown while locked, and then nothing starts.
            as_one_of_several: self.settings().is_ok_and(|s| multi_instance(&s.launch)),
            switched: false,
        };
        self.queue_start(clients, account, goal, start)
    }

    fn queue_start(
        self: &Arc<Self>,
        clients: &Clients,
        account: AccountId,
        goal: Goal,
        start: Start,
    ) -> bool {
        let engine = Arc::downgrade(self);
        self.say_if_held(clients, account);
        let queued = clients.queue.enqueue(account, move |progress| {
            let (engine, goal) = (Weak::clone(&engine), goal.clone());
            async move {
                let engine = engine.upgrade().ok_or(LaunchError::Cancelled)?;
                engine.start_client(goal, start, progress).await
            }
        });
        if queued {
            let relaunch = start.automatic;
            self.note(account, HistoryKind::LaunchQueued { relaunch });
        }
        queued
    }

    async fn start_client(
        self: &Arc<Self>,
        goal: Goal,
        start: Start,
        progress: Progress,
    ) -> Result<Option<ProcessKey>, LaunchError> {
        let account = progress.account();
        let clients = self.clients.as_ref().ok_or(LaunchError::Cancelled)?;
        let had = self.store.credential(account).ok().map(|who| who.cookie);
        let result = self
            .try_start(clients, goal, start, &progress)
            .await
            .map_err(|error| match error {
                EngineError::Api(error) => error.into(),
                EngineError::Launch(error) => error,
                // The account was removed, or the app locked, while it waited.
                EngineError::NoSuchAccount | EngineError::Locked => LaunchError::Cancelled,
                other => LaunchError::Spawn(std::io::Error::other(other.explain().message)),
            });
        let relaunch = start.automatic;
        match &result {
            Ok(_) => self.note(account, HistoryKind::LaunchStarted { relaunch }),
            Err(LaunchError::Cancelled) => {}
            Err(error) => {
                let why = LaunchFailure::from(error);
                self.note(account, HistoryKind::LaunchFailed { why, relaunch });
            }
        }
        if let Err(error) = &result {
            self.schedule_launch_failed(account, error).await;
            if start.automatic && !matches!(error, LaunchError::Cancelled) {
                let refused = matches!(error, LaunchError::Api(ApiError::RateLimited { .. }));
                lock(&clients.watch).relaunch_failed(account, refused, self.clock.now());
                if start.restart {
                    self.restart_failed(account);
                }
            }
            if matches!(error, LaunchError::Api(ApiError::SessionExpired)) {
                self.emit(Event::Health {
                    account,
                    health: SessionHealth::Expired,
                });
            }
            self.note_launch_error(account, had.as_ref(), error).await;
        }
        result
    }

    async fn close_by_rule(&self, clients: &Clients, process: ProcessKey, said: String) -> bool {
        match clients.close(process).await {
            Ok(()) => {
                self.emit(Event::Notice {
                    severity: Severity::Info,
                    message: said,
                    next_step: None,
                });
                true
            }
            Err(error) => {
                self.warn(Severity::Warning, &error);
                false
            }
        }
    }

    fn note_closed(
        &self,
        rules: &[(ProcessKey, Option<AccountId>, CloseReason)],
        process: ProcessKey,
    ) {
        if let Some((_, account, reason)) = rules.iter().find(|(key, ..)| *key == process) {
            let rule = closed_for(*reason);
            self.note(*account, HistoryKind::WatcherClosed { rule });
        }
    }

    /// With relaunching on, its limits take over. Without it nothing tries
    /// again, so the user has to hear that the account is not running.
    fn restart_failed(&self, account: AccountId) {
        let retried = self.store.read(|data| {
            store::find(data, account)
                .is_some_and(|r| data.grouping.relaunch_for(&r.account).enabled)
        });
        if retried.unwrap_or(false) {
            return;
        }
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message: format!(
                "{} was closed for its timed restart and could not be started again.",
                self.public_name(account)
            ),
            next_step: Some("Launch the account by hand.".to_owned()),
        });
    }

    async fn note_launch_error(
        &self,
        account: AccountId,
        used: Option<&SecretString>,
        error: &LaunchError,
    ) {
        let told = match error {
            // Nothing was tried, so nothing was learned.
            LaunchError::Cancelled
            | LaunchError::NeedsMultiInstance
            | LaunchError::AccountExpired
            | LaunchError::AccountModerated => return,
            LaunchError::Api(error) => AccountState::told_by(error),
            _ => None,
        };
        let verdict = match told {
            Some((kind, reason)) => Verdict::Fault(kind, reason.to_owned()),
            None => Verdict::Fault(StateKind::LaunchFailed, error.explain().message),
        };
        self.judge_and_save(account, used, verdict).await;
    }

    async fn try_start(
        self: &Arc<Self>,
        clients: &Clients,
        goal: Goal,
        start: Start,
        progress: &Progress,
    ) -> Result<Option<ProcessKey>, EngineError> {
        let id = progress.account();
        let settings = self.settings()?.launch;
        let multi = multi_instance(&settings);
        if multi {
            clients.hold(&settings)?;
        } else {
            // Without multi-instance a new client closes the one running. That
            // is how a user switches accounts, but not what a relaunch may do,
            // nor a job queued to run beside others before the setting changed.
            let beside = start.automatic || start.as_one_of_several;
            if beside && progress.launched_since_queued()
                || start.automatic && lock(&clients.watch).others_run(id)
            {
                return Err(LaunchError::NeedsMultiInstance.into());
            }
        }
        if let Some(error) = self.refusal_of(id)? {
            return Err(error.into());
        }
        let state = self
            .store
            .read(|data| store::find(data, id).map(|r| r.account.state.clone()))?;
        if (start.automatic || start.switched) && state.is_some_and(|state| state.blocks_relaunch())
        {
            return Err(LaunchError::Cancelled.into());
        }
        // A sign-in that is being renewed is waited for.
        drop(self.signing.lock().await);
        let who = self.store.credential(id)?;
        let grouped = self
            .group_server(clients, id, &who, &goal, &settings)
            .await?;
        let resolved = match (grouped, &goal.target) {
            (Some(server), _) => server,
            (None, &JoinTarget::Place { place }) if settings.shuffle_server => {
                self.pick_server(&who, place, &settings).await
            }
            (None, target) => self.api.resolve_target(&who, target.clone()).await?,
        };
        // Before the running client is closed for the new one.
        if settings.check_experience_ban {
            self.check_ban(clients, id, &who, &resolved).await?;
        }
        if start.automatic || settings.close_previous_instance {
            let old = lock(&clients.watch).replaceable(id);
            for process in old {
                if let Err(error) = clients.close(process).await {
                    tracing::warn!(account = %id, %error, "the previous client stayed open");
                }
            }
        }
        self.check_client_path(clients, &settings);
        self.clean_before_launch(clients).await;
        // Read again: the cookie may have been replaced meanwhile. The ticket
        // comes last because it is short-lived.
        let ticket = self.launch_ticket(id).await?;
        let (account, group_fps) = self
            .store
            .read(|data| {
                let record = store::find(data, id)?;
                // A cap of its own wins over the group's; the default launch cap
                // is used after both.
                let group_fps = goal
                    .group
                    .as_deref()
                    .and_then(|group| data.grouping.config(group))
                    .and_then(|config| config.fps_cap);
                Some((record.account.clone(), group_fps))
            })?
            .ok_or(EngineError::NoSuchAccount)?;
        // Twelve digits at most, like the website's.
        let tracker = BrowserTrackerId((Uuid::new_v4().as_u128() % 1_000_000_000_000) as u64);

        let window = goal.window.or(account.window);
        lock(&clients.watch).starting(id, tracker, goal.clone(), window);
        progress.starting();
        let request = LaunchRequest {
            account: id,
            target: resolved,
            ticket,
            tracker,
            fps_cap: account.fps_cap.or(group_fps),
            priority: account.priority,
        };
        let process = clients.launcher.launch(request).await?;
        // No await from here on: a cancelled launch must not lose its client.
        lock(&clients.watch).started(id, tracker, process, !multi);
        if let (Some(process), Some(time)) = (process, settings.suspend_after_launch) {
            clients.hold_frozen(process, time);
        }
        // At once, because a rejoin, a done mark and a restart of the app depend
        // on it. The save that follows writes it.
        self.store.stage_progress(|data| {
            let Some(record) = store::find_mut(data, id) else {
                return false;
            };
            record.account.browser_tracker_id = Some(tracker);
            record.account.last_target = Some(goal.target.clone());
            record.account.playing_in = goal.group.clone();
            true
        });
        let engine = Arc::clone(self);
        tokio::spawn(async move { engine.record_launch(id, &goal.target).await });
        Ok(process)
    }

    /// A server with room and players in it. An ordinary join when there is
    /// none or the list cannot be read.
    async fn pick_server(
        &self,
        who: &Credential,
        place: PlaceId,
        settings: &LaunchSettings,
    ) -> JoinTarget {
        let smallest = settings.shuffle_prefers_smallest;
        let pages = if smallest {
            1
        } else {
            settings.shuffle_pages.max(1)
        };
        let mut found = Vec::new();
        let mut cursor = None;
        for page in 0..pages {
            // Pages are asked for no faster than accounts are launched.
            if page > 0 {
                tokio::time::sleep(settings.delay).await;
            }
            let order = ServerOrder::FewestPlayersFirst;
            let page = self.api.servers(Some(who), place, order, cursor.as_deref());
            let page = match page.await {
                Ok(page) => page,
                Err(error) => {
                    tracing::warn!(%error, "the server list could not be read");
                    // What follows is a request too, so the wait comes first.
                    if let ApiError::RateLimited { retry_after } = error {
                        let wait = retry_after.unwrap_or(settings.delay);
                        tokio::time::sleep(wait.min(settings.max_delay)).await;
                    }
                    break;
                }
            };
            let open = page.items.into_iter();
            found.extend(open.filter(|s| s.playing > 0 && s.playing < s.max_players));
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        let choice = if smallest {
            found.iter().min_by_key(|server| server.playing)
        } else {
            let count = (found.len() as u128).max(1);
            found.get((Uuid::new_v4().as_u128() % count) as usize)
        };
        self.say_if_no_server(choice.is_none());
        choice.map_or(JoinTarget::Place { place }, |server| JoinTarget::Server {
            place,
            job: server.job,
        })
    }

    /// Says once that no server could be picked, until one is picked again.
    fn say_if_no_server(&self, none: bool) {
        let Some(clients) = &self.clients else {
            return;
        };
        if clients.said_no_server.swap(none, Ordering::SeqCst) || !none {
            return;
        }
        self.emit(Event::Notice {
            severity: Severity::Info,
            message: "No server could be picked, so the game is joined the ordinary way."
                .to_owned(),
            next_step: Some("Roblox chooses the server. This is said once.".to_owned()),
        });
    }

    /// Launches the account again to where it was last sent, or else to its
    /// saved game.
    pub fn launch_again(self: &Arc<Self>, account: AccountId) -> Result<usize, EngineError> {
        let last = lock(&self.clients()?.watch).goal_of(account);
        let goal = match last {
            Some(goal) => goal,
            None => self
                .store
                .read(|data| store::find(data, account)?.account.saved_target.clone())?
                .map(|target| Goal {
                    target,
                    window: None,
                    group: None,
                })
                .ok_or(ApiError::InvalidInput("There is no game to launch."))?,
        };
        self.launch_goals(vec![(account, goal)])
    }

    async fn record_launch(&self, id: AccountId, target: &JoinTarget) {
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
        let mut cleared = None;
        let saved = self
            .change(|data| {
                if let Some(record) = store::find_mut(data, id) {
                    record.account.last_used = Some(OffsetDateTime::now_utc());
                    if let Some(state) = record.account.state.proved(Proof::Launch) {
                        record.account.state = state.clone();
                        cleared = Some(state);
                    }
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
        if let Some(state) = cleared {
            self.emit(Event::AccountState { account: id, state });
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

    /// The latest stage of every account queued so far, for a listener that
    /// missed events.
    pub fn launch_stages(&self) -> Result<HashMap<AccountId, LaunchStage>, EngineError> {
        Ok(self.clients()?.queue.stages())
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

    /// Accounts whose client was lost and is not back yet.
    pub fn relaunches(&self) -> Result<Vec<(AccountId, RelaunchStatus)>, EngineError> {
        let watch = lock(&self.clients()?.watch);
        let all = watch.relaunches().iter();
        Ok(all.map(|(id, status)| (*id, status.clone())).collect())
    }

    /// Closes a client because the user asked. It is not relaunched, and the
    /// process ends at once without asking its window.
    pub async fn close_client(&self, process: ProcessKey) -> Result<(), EngineError> {
        let clients = self.clients()?;
        let account = {
            let mut watch = lock(&clients.watch);
            let account = watch.account_of(process);
            // In the same lock: a scan must not find a fault in a client the
            // user is closing.
            watch.expect_exit(process);
            if let Some(account) = account {
                watch.forget_failures(account);
            }
            account
        };
        if let Some(account) = account {
            clients.queue.cancel(account);
        }
        clients.kill(process).await
    }

    /// What is running now: the account, where it was sent and its window.
    pub(crate) async fn running_now(
        &self,
    ) -> Result<Vec<(AccountId, JoinTarget, Option<WindowRect>)>, EngineError> {
        let clients = self.clients()?;
        let goals: Vec<_> = {
            let watch = lock(&clients.watch);
            let running = watch.snapshots().into_iter();
            running
                .filter_map(|s| {
                    let account = s.account?;
                    Some((s.process, account, watch.goal_of(account)?.target))
                })
                .collect()
        };
        let processes = Arc::clone(&clients.processes);
        blocking(move || {
            let seen =
                |(process, account, target)| (account, target, processes.window_rect(process).ok());
            goals.into_iter().map(seen).collect()
        })
        .await
    }

    // -------------------------------------------------------------- windows

    async fn with_window(
        &self,
        act: impl FnOnce(&dyn ProcessControl) -> Result<(), WatchError> + Send + 'static,
    ) -> Result<(), EngineError> {
        let processes = Arc::clone(&self.clients()?.processes);
        Ok(blocking(move || act(&*processes)).await??)
    }

    pub async fn focus_client(&self, process: ProcessKey) -> Result<(), EngineError> {
        self.with_window(move |windows| windows.focus(process))
            .await
    }

    pub async fn minimise_client(&self, process: ProcessKey) -> Result<(), EngineError> {
        self.with_window(move |windows| windows.minimise(process))
            .await
    }

    /// Focuses the newest client of an account.
    pub async fn focus_account(&self, account: AccountId) -> Result<(), EngineError> {
        let mut running = self.instances()?.into_iter().rev();
        let client = running.find(|s| s.account == Some(account));
        self.focus_client(client.ok_or(WatchError::Gone)?.process)
            .await
    }

    /// Work areas of all monitors, primary first.
    pub async fn monitors(&self) -> Result<Vec<WindowRect>, EngineError> {
        let processes = Arc::clone(&self.clients()?.processes);
        Ok(blocking(move || processes.monitors()).await??)
    }

    /// Tiles the windows of all running clients, in the order and with the gaps
    /// the settings give.
    pub async fn arrange_windows(&self, spread: Spread) -> Result<(), EngineError> {
        self.tile(spread, self.instances()?).await
    }

    async fn tile(
        &self,
        spread: Spread,
        mut running: Vec<InstanceSnapshot>,
    ) -> Result<(), EngineError> {
        let grid = system::grid_of(&mut running, &self.settings()?, &self.accounts()?);
        self.with_window(move |windows| {
            let keys = running.iter().map(|s| s.process);
            let open: Vec<_> = keys.filter(|k| windows.window_rect(*k).is_ok()).collect();
            let tiles = layout::arrange_as(&windows.monitors()?, open.len(), spread, grid);
            let mut result = Ok(());
            for (process, tile) in open.into_iter().zip(tiles) {
                // One window that fails does not stop the others.
                result = result.and(windows.move_window(process, tile));
            }
            result
        })
        .await
    }

    async fn place_windows(
        &self,
        clients: &Clients,
        moves: Vec<(ProcessKey, WindowRect)>,
    ) -> Result<(), EngineError> {
        if moves.is_empty() {
            return Ok(());
        }
        let processes = Arc::clone(&clients.processes);
        let failed = blocking(move || {
            let monitors = processes.monitors()?;
            let mut failed = Vec::new();
            for (process, saved) in moves {
                let Some(rect) = layout::clamp(saved, &monitors) else {
                    continue;
                };
                if let Err(error) = processes.move_window(process, rect) {
                    failed.push((process, saved, error));
                }
            }
            Ok::<_, WatchError>(failed)
        });
        for (process, saved, error) in failed.await?? {
            if matches!(error, WatchError::NoWindow) {
                lock(&clients.watch).place_later(process, saved);
            } else {
                tracing::warn!(%error, "a window was not moved into place");
            }
        }
        Ok(())
    }

    async fn remember_windows(
        &self,
        clients: &Clients,
        rules: WatchRules,
        now: OffsetDateTime,
    ) -> Result<(), EngineError> {
        let mut placed = lock(&clients.watch).placed();
        // Those are not where the user put them.
        placed.retain(|(_, process)| !lock(&clients.fitted).contains_key(process));
        if !rules.remember_windows || placed.is_empty() {
            return Ok(());
        }
        let processes = Arc::clone(&clients.processes);
        let look = move || {
            let rect = |(account, key)| Some((account, key, processes.window_rect(key).ok()?));
            let rects: Vec<_> = placed.into_iter().filter_map(rect).collect();
            Ok::<_, WatchError>((processes.monitors()?, rects))
        };
        let (monitors, rects) = blocking(look).await??;
        let settled: Vec<_> = {
            let mut watch = lock(&clients.watch);
            let still = rects.into_iter().filter(|r| watch.is_settled(r.1, r.2));
            still.collect()
        };
        let seen: Vec<_> = self.store.read(|data| {
            let seen = settled.into_iter().filter_map(|(account, process, rect)| {
                Some(WindowSeen {
                    account,
                    process,
                    is_tray: false,
                    rect,
                    saved: store::find(data, account)?.account.window,
                })
            });
            seen.collect()
        })?;
        let changed = layout::to_remember(&rules, &monitors, &seen, now);
        if changed.is_empty() {
            return Ok(());
        }
        self.change(|data| {
            for (account, rect) in changed {
                if let Some(record) = store::find_mut(data, account) {
                    record.account.window = Some(rect);
                }
            }
        })
        .await
    }

    pub(crate) async fn scan(self: &Arc<Self>, now: impl Into<Now>) -> Result<(), EngineError> {
        let now = now.into();
        let clients = self.clients()?;
        let known = lock(&clients.watch).known();
        let (processes, logs) = (Arc::clone(&clients.processes), Arc::clone(&clients.logs));
        let asked = known.clone();
        let rules = self.settings()?.watch;
        let want_load = rules.enabled && rules.close_above_memory_load.is_some();
        let (mut samples, logs, memory_load) =
            blocking(move || look(&*processes, &logs, &asked, want_load)).await??;
        if clients.retry_thaw() {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: "A suspended client could not be resumed.".to_owned(),
                next_step: Some(
                    "Suigin tries again at each check. If it stays frozen, close it.".to_owned(),
                ),
            });
        }
        clients.excuse_frozen(&mut samples);
        // Before anything judges a title.
        let titles = system::own_titles(&mut samples);
        let alive = samples.iter().map(|s| s.key).collect();
        let scan = Scan {
            known,
            samples,
            logs,
            memory_load,
            queue_paused: clients.queue.is_paused(),
            queue_busy: clients.queue.stages().values().any(|s| !s.is_final()),
        };
        let (settings, accounts) = self.store.read(|data| {
            let watched = data.accounts.iter().map(|record| Watched {
                id: record.account.id,
                policy: data.grouping.relaunch_for(&record.account),
                tracker: record.account.browser_tracker_id,
                last_goal: record.account.last_target.clone().map(|target| Goal {
                    target,
                    window: None,
                    group: record.account.playing_in.clone(),
                }),
                held: record.account.state.blocks_relaunch(),
                exempt: record.account.watch.skip_rules || record.account.protected,
                restart: match record.account.protected {
                    true => ram_core::instance::RestartOverride::Off,
                    false => record.account.restart,
                },
                name: crate::notify::shown_name(data, &record.account),
            });
            (data.settings.clone(), watched.collect::<Vec<_>>())
        })?;
        let (plan, awake, any_client) = {
            let mut watch = lock(&clients.watch);
            let plan = watch.apply(&scan, &settings, &accounts, now);
            let mut samples = scan.samples.iter();
            let open = samples.any(|s| !s.is_tray || s.window_title.is_some());
            (plan, watch.awake(), open || !watch.in_tray().is_empty())
        };
        if plan.sign_in_refused {
            self.note(None, HistoryKind::RateLimited);
            clients.queue.slow_down(SIGN_INS_APART, SIGN_INS_SLOW_FOR);
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: "Roblox refused a sign-in: too many accounts started in a short time."
                    .to_owned(),
                next_step: Some(
                    "Launches are a minute apart for at least ten minutes. Accounts with rejoin \
                     on are started again."
                        .to_owned(),
                ),
            });
        }
        self.note_seen(&plan.events);
        self.schedule_disconnects(&plan.events).await;
        for event in plan.events {
            self.emit(event);
        }
        for (process, said) in plan.close {
            if self.close_by_rule(clients, process, said).await {
                self.note_closed(&plan.rules, process);
            }
        }
        for (process, said, account, goal) in plan.restart {
            let closed = self.close_by_rule(clients, process, said).await;
            if closed {
                self.note_closed(&plan.rules, process);
            }
            if lock(&clients.watch).take_restart(account) && closed {
                self.enqueue(clients, account, goal, true, true);
            }
        }
        for (account, goal) in plan.relaunch {
            self.enqueue(clients, account, goal, true, false);
        }
        if !plan.minimise.is_empty() {
            let processes = Arc::clone(&clients.processes);
            blocking(move || {
                for process in plan.minimise {
                    // One that has no window or has ended needs nothing.
                    let _ = processes.minimise(process);
                }
            })
            .await?;
        }
        self.place_windows(clients, plan.place).await?;
        self.tend_clients(clients, titles, alive, any_client)
            .await?;
        self.tend_privacy(clients, any_client).await?;
        self.remember_windows(clients, settings.watch, now.local)
            .await?;
        let launch = self.settings()?.launch;
        self.tend_helper(clients, &launch).await;
        self.tend_unlocker(clients, settings.unlocker, any_client, now.steady)
            .await?;
        self.run_scripts(clients, awake).await;
        self.run_schedules(clients, awake).await;
        self.rotate(clients).await;
        self.fit_windows(clients, &plan.settled).await?;
        self.arrange_launched(clients, &plan.settled).await?;
        // After the switches: a finished account's turn passes on first.
        self.remove_done(clients).await;
        self.save_history_if_due().await;
        self.want_awake(any_client || self.work_waits());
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
        match engine.scan(engine.clock.now()).await {
            Ok(()) | Err(EngineError::Locked) => {}
            Err(error) => tracing::warn!(%error, "clients could not be checked"),
        }
    }
}
