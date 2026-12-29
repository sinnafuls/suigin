//! What the engine knows about running clients, and what each scan means.
//! Nothing here does I/O.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use ram_core::clock::Now;
use ram_core::instance::{
    ConnectionState, InstanceSnapshot, ProcessKey, RelaunchPolicy, RelaunchStatus, RestartOverride,
    WindowRect,
};
use ram_core::settings::Settings;
use ram_core::traits::ProcessSample;
use ram_core::{AccountId, BrowserTrackerId, Event, JoinTarget, Severity};
use ram_watch::ages::Ages;
use ram_watch::logs::{CLIENT_LEFT, LogSnapshot, exit_state, match_logs};
use ram_watch::relaunch::{Decision, RelaunchTracker};
use ram_watch::rules::{self, CloseReason, Observed, Pc, START_GRACE};
use time::OffsetDateTime;

use crate::clients::multi_instance;

struct Client {
    account: Option<AccountId>,
    tracker: Option<BrowserTrackerId>,
    tray: bool,
    /// `None` until a scan has seen it.
    last: Option<InstanceSnapshot>,
}

/// How long a client started through Windows' `roblox-player:` handler may take
/// to show up. The installer behind it can update Roblox first.
const CLIENT_AWAITED: Duration = Duration::from_secs(5 * 60);

/// The facts one scan collected.
pub(crate) struct Scan {
    /// Clients known when the scan began. Only these can have ended: one that
    /// started during the scan may be missing from `samples`.
    pub known: Vec<ProcessKey>,
    pub samples: Vec<ProcessSample>,
    pub logs: Vec<LogSnapshot>,
    /// Percentage of the PC's memory in use, when a rule asks for it.
    pub memory_load: Option<u8>,
    pub queue_paused: bool,
    /// A launch is waiting or under way.
    pub queue_busy: bool,
}

/// What the vault says about an account.
pub(crate) struct Watched {
    pub id: AccountId,
    pub policy: RelaunchPolicy,
    /// The account's state forbids starting it without being asked.
    pub held: bool,
    /// Of its last launch, so clients are recognised after a restart.
    pub tracker: Option<BrowserTrackerId>,
    /// Where it was last sent, for a client started before this run of the app.
    pub last_goal: Option<Goal>,
    pub restart: RestartOverride,
    /// The rules never close its client.
    pub exempt: bool,
    /// As notices may show it.
    pub name: String,
}

#[derive(Default)]
pub(crate) struct Plan {
    pub events: Vec<Event>,
    /// Each with what to say once it is closed.
    pub close: Vec<(ProcessKey, String)>,
    /// The rule behind each close or restart.
    pub rules: Vec<(ProcessKey, Option<AccountId>, CloseReason)>,
    pub relaunch: Vec<(AccountId, Goal)>,
    /// Closed first, and started again only if that worked.
    pub restart: Vec<(ProcessKey, String, AccountId, Goal)>,
    pub minimise: Vec<ProcessKey>,
    pub place: Vec<(ProcessKey, WindowRect)>,
    /// Clients whose window is there and no longer positions itself.
    pub settled: Vec<(ProcessKey, AccountId)>,
    /// Roblox refused another client's sign-in because there were too many.
    pub sign_in_refused: bool,
}

/// What an account was last launched for.
#[derive(Clone)]
pub(crate) struct Goal {
    pub target: JoinTarget,
    /// Overrides the position saved with the account.
    pub window: Option<WindowRect>,
    /// The group it was launched from, whose rejoin rules it follows.
    pub group: Option<String>,
}

pub(crate) struct Watch {
    since: OffsetDateTime,
    clients: HashMap<ProcessKey, Client>,
    launches: HashMap<BrowserTrackerId, AccountId>,
    goals: HashMap<AccountId, Goal>,
    /// Windows still to be moved into place, once.
    placing: HashMap<BrowserTrackerId, WindowRect>,
    /// Window positions at the previous scan.
    positions: HashMap<ProcessKey, WindowRect>,
    /// Expected to end, so their exit is not a crash.
    closing: HashSet<ProcessKey>,
    relaunch: RelaunchTracker,
    /// Accounts with a lost client, as last announced.
    waiting: HashMap<AccountId, RelaunchStatus>,
    ages: Ages,
    /// Clients launched by this run of the app.
    started_here: HashSet<BrowserTrackerId>,
    /// When all clients were last closed or minimised together, or the timer
    /// for it was switched on. On the clock of `ages`.
    closed_all: Option<Duration>,
    minimised: Option<Duration>,
    memory_closed: Option<Duration>,
    /// Timed restarts whose client is being closed.
    restarting: HashSet<AccountId>,
    /// Clients whose refused sign-in was already answered.
    refused: HashSet<ProcessKey>,
    /// Launches that gave no process, and since when a client is awaited.
    awaited: HashMap<AccountId, (BrowserTrackerId, Duration)>,
}

/// A client the settings may act on.
pub(crate) struct Tracked {
    pub process: ProcessKey,
    pub account: Option<AccountId>,
    /// Started by this run of the app.
    pub new: bool,
    /// A saved position is still waiting to be applied.
    pub placed: bool,
}

/// Whether `every` has passed since `last`, which then moves on. Switching the
/// timer on starts it, and `None` switches it off.
fn due(last: &mut Option<Duration>, every: Option<Duration>, now: Duration) -> bool {
    let Some(every) = every else {
        *last = None;
        return false;
    };
    let due = now - *last.get_or_insert(now) >= every;
    if due {
        *last = Some(now);
    }
    due
}

impl Watch {
    pub fn new(since: OffsetDateTime) -> Self {
        Self {
            since,
            clients: HashMap::new(),
            launches: HashMap::new(),
            goals: HashMap::new(),
            placing: HashMap::new(),
            positions: HashMap::new(),
            closing: HashSet::new(),
            relaunch: RelaunchTracker::new(),
            waiting: HashMap::new(),
            ages: Ages::default(),
            started_here: HashSet::new(),
            closed_all: None,
            minimised: None,
            memory_closed: None,
            restarting: HashSet::new(),
            refused: HashSet::new(),
            awaited: HashMap::new(),
        }
    }

    /// Awake time counted by the scans.
    pub fn awake(&self) -> Duration {
        self.ages.now()
    }

    pub fn has_client(&self, account: AccountId) -> bool {
        self.clients.values().any(|c| c.account == Some(account))
    }

    /// Tray processes that took over a launch and now are a client.
    pub fn in_tray(&self) -> Vec<ProcessKey> {
        let hosts = self.clients.iter().filter(|(_, client)| client.tray);
        hosts.map(|(key, _)| *key).collect()
    }

    pub fn known(&self) -> Vec<ProcessKey> {
        self.clients.keys().copied().collect()
    }

    /// Whether a client that is not this account's is open. Roblox waiting in
    /// the tray is nobody's game.
    pub fn others_run(&self, account: AccountId) -> bool {
        let mut clients = self.clients.values();
        clients.any(|c| !c.tray && c.account != Some(account))
    }

    pub fn snapshots(&self) -> Vec<InstanceSnapshot> {
        let mut all: Vec<_> = self
            .clients
            .values()
            .filter_map(|c| c.last.clone())
            .collect();
        all.sort_by_key(|s| (s.process.started, s.process.pid));
        all
    }

    pub fn account_of(&self, process: ProcessKey) -> Option<AccountId> {
        self.clients.get(&process)?.account
    }

    /// Every client but Roblox's tray process and those being closed.
    pub fn tracked(&self) -> Vec<Tracked> {
        self.clients
            .iter()
            .filter(|(key, c)| !c.tray && !self.closing.contains(*key))
            .map(|(key, c)| Tracked {
                process: *key,
                account: c.account,
                new: c.tracker.is_some_and(|t| self.started_here.contains(&t)),
                placed: c.tracker.is_some_and(|t| self.placing.contains_key(&t)),
            })
            .collect()
    }

    /// The account's clients that may be closed to make room for a new one.
    pub fn replaceable(&self, account: AccountId) -> Vec<ProcessKey> {
        self.clients
            .iter()
            .filter(|(_, c)| c.account == Some(account) && !c.tray)
            .map(|(key, _)| *key)
            .collect()
    }

    /// The user launched or closed the account by hand: old failures are void.
    pub fn forget_failures(&mut self, account: AccountId) {
        self.awaited.remove(&account);
        self.restarting.remove(&account);
        self.relaunch.forget(account);
    }

    /// Whether the restart is still wanted: the user did not close or launch
    /// the account while its client was closing.
    pub fn take_restart(&mut self, account: AccountId) -> bool {
        self.restarting.remove(&account)
    }

    pub fn relaunches(&self) -> &HashMap<AccountId, RelaunchStatus> {
        &self.waiting
    }

    pub fn expect_exit(&mut self, process: ProcessKey) {
        self.closing.insert(process);
    }

    pub fn still_running(&mut self, process: ProcessKey) {
        self.closing.remove(&process);
    }

    /// Before the start, so that a scan during it recognises the client.
    pub fn starting(
        &mut self,
        account: AccountId,
        tracker: BrowserTrackerId,
        goal: Goal,
        window: Option<WindowRect>,
    ) {
        self.launches.insert(tracker, account);
        self.started_here.insert(tracker);
        self.goals.insert(account, goal);
        if let Some(window) = window {
            self.placing.insert(tracker, window);
        }
    }

    /// The window was not there after all: try again at the next scan.
    pub fn place_later(&mut self, process: ProcessKey, window: WindowRect) {
        if let Some(tracker) = self.clients.get(&process).and_then(|c| c.tracker) {
            self.placing.insert(tracker, window);
        }
    }

    /// Whether the account has a client or is about to get one back, so that
    /// its place on the screen is kept.
    pub fn keeps_place(&self, account: AccountId) -> bool {
        self.has_client(account)
            || self.awaited.contains_key(&account)
            || matches!(
                self.waiting.get(&account),
                Some(RelaunchStatus::Waiting { .. })
            )
    }

    /// Clients whose window position may be worth remembering.
    pub fn placed(&self) -> Vec<(AccountId, ProcessKey)> {
        self.clients
            .iter()
            .filter(|(_, c)| !c.tray && c.tracker.is_none_or(|t| !self.placing.contains_key(&t)))
            .filter_map(|(key, c)| Some((c.account?, *key)))
            .collect()
    }

    /// Whether the window is where it was at the previous scan, so that a
    /// window being dragged is not saved over and over.
    pub fn is_settled(&mut self, process: ProcessKey, rect: WindowRect) -> bool {
        self.positions.insert(process, rect) == Some(rect)
    }

    /// `replaces_others`: without multi-instance, Roblox closes the client that
    /// was running. That is not a crash, and relaunching it would close this
    /// one in turn.
    pub fn started(
        &mut self,
        account: AccountId,
        tracker: BrowserTrackerId,
        process: Option<ProcessKey>,
        replaces_others: bool,
    ) {
        if replaces_others {
            self.closing.extend(self.clients.keys().copied());
        }
        if let Some(process) = process {
            self.closing.remove(&process);
            self.clients.insert(
                process,
                Client {
                    account: Some(account),
                    tracker: Some(tracker),
                    tray: false,
                    last: None,
                },
            );
            self.awaited.remove(&account);
        } else {
            self.awaited.insert(account, (tracker, self.ages.now()));
        }
    }

    /// `refused`: Roblox said there were too many requests.
    pub fn relaunch_failed(&mut self, account: AccountId, refused: bool, now: Now) {
        if refused {
            self.relaunch.refused(account);
        }
        self.relaunch.launch_failed(account, now);
    }

    pub fn rename_group(&mut self, old: &str, new: &str) {
        for goal in self.goals.values_mut() {
            if goal.group.as_deref() == Some(old) {
                goal.group = Some(new.to_owned());
            }
        }
    }

    /// Launches that were handed to Windows and never showed a client count as
    /// failed. Not while a client is open that may be the one.
    fn give_up_waiting(&mut self, now: Now) {
        let clients = &self.clients;
        self.awaited
            .retain(|_, (tracker, _)| !clients.values().any(|c| c.tracker == Some(*tracker)));
        if clients.values().any(|c| c.account.is_none() && !c.tray) {
            return;
        }
        let awake = self.ages.now();
        let relaunch = &mut self.relaunch;
        self.awaited.retain(|account, (_, since)| {
            let waiting = awake.saturating_sub(*since) < CLIENT_AWAITED;
            if !waiting {
                relaunch.launch_failed(*account, now);
            }
            waiting
        });
    }

    /// The local time of `now` must carry the offset, for quiet hours.
    pub fn apply(
        &mut self,
        scan: &Scan,
        settings: &Settings,
        accounts: &[Watched],
        now: Now,
    ) -> Plan {
        let mut plan = Plan::default();
        for account in accounts {
            if let Some(tracker) = account.tracker {
                self.launches.entry(tracker).or_insert(account.id);
            }
            if let Some(goal) = &account.last_goal {
                self.goals.entry(account.id).or_insert_with(|| goal.clone());
            }
        }
        let policies: HashMap<_, _> = accounts.iter().map(|a| (a.id, &a.policy)).collect();

        let mut trackers: HashMap<_, _> = scan.samples.iter().map(|s| (s.key, None)).collect();
        trackers.extend(self.clients.iter().map(|(key, c)| (*key, c.tracker)));
        let processes: Vec<_> = trackers.into_iter().collect();
        self.ages.tick(now.steady, settings.watch.scan_interval);
        let matched = match_logs(&processes, &scan.logs);
        let log_of = |key: ProcessKey| matched.get(&key).map(|&index| &scan.logs[index]);

        self.refused.retain(|key| matched.contains_key(key));
        for (key, &index) in &matched {
            let log = &scan.logs[index].state;
            if log.sign_in_failed && log.sign_in_status == Some(429) {
                let new = self.refused.insert(*key);
                plan.sign_in_refused |= new;
                let by_log = log.tracker.and_then(|t| self.launches.get(&t)).copied();
                let account = by_log.or_else(|| self.clients.get(key)?.account);
                if let Some(account) = account.filter(|_| new) {
                    self.relaunch.refused(account);
                }
            }
        }

        self.ended(scan, &policies, log_of, now, &mut plan);
        self.running(scan, &policies, log_of, now, &mut plan);
        self.give_up_waiting(now);
        self.enforce(scan, settings, accounts, log_of, now, &mut plan);
        self.decide(settings, accounts, now, &mut plan);
        self.place(scan, now.local, &mut plan);
        plan
    }

    /// Moves a window only once the client is past starting, because it may
    /// still position itself until then.
    fn place(&mut self, scan: &Scan, now: OffsetDateTime, plan: &mut Plan) {
        for sample in scan.samples.iter().filter(|s| s.window_title.is_some()) {
            let Some(client) = self.clients.get(&sample.key) else {
                continue;
            };
            let starting = client
                .last
                .as_ref()
                .is_none_or(|last| last.connection == ConnectionState::Starting);
            let age = now - ram_watch::process_started_at(sample.key);
            if starting && age < START_GRACE {
                continue;
            }
            if let Some(window) = client.tracker.and_then(|t| self.placing.remove(&t)) {
                plan.place.push((sample.key, window));
            }
            if let Some(account) = client.account.filter(|_| !client.tray) {
                plan.settled.push((sample.key, account));
            }
        }
    }

    fn ended<'a>(
        &mut self,
        scan: &'a Scan,
        policies: &HashMap<AccountId, &RelaunchPolicy>,
        log_of: impl Fn(ProcessKey) -> Option<&'a LogSnapshot>,
        now: Now,
        plan: &mut Plan,
    ) {
        let alive: HashSet<_> = scan.samples.iter().map(|s| s.key).collect();
        for &key in scan.known.iter().filter(|key| !alive.contains(key)) {
            let Some(mut client) = self.clients.remove(&key) else {
                continue;
            };
            // It may have ended before a scan saw whose log this is.
            client.tracker = client
                .tracker
                .or(log_of(key).and_then(|log| log.state.tracker));
            let by_log = client.tracker.and_then(|t| self.launches.get(&t));
            client.account = client.account.or(by_log.copied());
            self.awaited
                .retain(|_, (tracker, _)| client.tracker != Some(*tracker));
            self.positions.remove(&key);
            self.ages.forget(key);
            let expected = self.closing.remove(&key);
            // Roblox can hand a launch to its tray process and end ours.
            let handed_over = client.tracker.is_some()
                && scan.samples.iter().any(|sample| {
                    log_of(sample.key).is_some_and(|log| log.state.tracker == client.tracker)
                });
            let state = if expected || handed_over {
                ConnectionState::Exited { crashed: false }
            } else {
                exit_state(log_of(key).map(|log| &log.state))
            };
            if let Some(mut last) = client.last {
                last.connection = state.clone();
                plan.events.push(Event::Instance { instance: last });
            }
            plan.events.push(Event::InstanceGone {
                process: key,
                account: client.account,
            });
            let Some(account) = client.account else {
                continue;
            };
            if handed_over {
                // The tray process is older, and the relaunch tracker ignores
                // reports about older clients.
                self.relaunch.forget(account);
            } else if let Some(policy) = policies.get(&account)
                && !expected
            {
                self.relaunch.observe(account, key, &state, policy, now);
            }
        }
    }

    fn running<'a>(
        &mut self,
        scan: &'a Scan,
        policies: &HashMap<AccountId, &RelaunchPolicy>,
        log_of: impl Fn(ProcessKey) -> Option<&'a LogSnapshot>,
        now: Now,
        plan: &mut Plan,
    ) {
        for sample in &scan.samples {
            let key = sample.key;
            let log = log_of(key).map(|log| &log.state);
            let tracker = log.and_then(|log| log.tracker);
            let by_log = tracker.and_then(|t| self.launches.get(&t)).copied();
            if sample.is_tray && by_log.is_none() {
                continue;
            }
            let client = self.clients.entry(key).or_insert(Client {
                account: None,
                tracker: None,
                tray: false,
                last: None,
            });
            client.account = by_log.or(client.account);
            client.tracker = tracker.or(client.tracker);
            client.tray = sample.is_tray;

            let connection = log.map_or(ConnectionState::Starting, |log| log.connection.clone());
            let closing = self.closing.contains(&key);
            let last_error = match &connection {
                // Why it is being closed stays.
                _ if closing => client.last.as_ref().and_then(|l| l.last_error.clone()),
                ConnectionState::Disconnected { reason, .. } => Some(reason.clone()),
                ConnectionState::InGame => None,
                _ => client.last.as_ref().and_then(|l| l.last_error.clone()),
            };
            let snapshot = InstanceSnapshot {
                process: key,
                account: client.account,
                connection,
                place: log.and_then(|log| log.place),
                universe: log.and_then(|log| log.universe),
                job: log.and_then(|log| log.job),
                joined_at: log.and_then(|log| log.joined_at),
                memory_bytes: sample.memory_bytes,
                cpu_percent: sample.cpu_percent,
                last_error,
                responding: sample.responding,
                logged: log.is_some(),
            };
            if let Some(account) = client.account
                && let Some(policy) = policies.get(&account)
                && !self.closing.contains(&key)
            {
                self.relaunch
                    .observe(account, key, &snapshot.connection, policy, now);
            }
            if client.last.as_ref() != Some(&snapshot) {
                client.last = Some(snapshot.clone());
                plan.events.push(Event::Instance { instance: snapshot });
            }
        }
    }

    fn enforce<'a>(
        &mut self,
        scan: &'a Scan,
        settings: &Settings,
        accounts: &[Watched],
        log_of: impl Fn(ProcessKey) -> Option<&'a LogSnapshot>,
        now: Now,
        plan: &mut Plan,
    ) {
        let watch = &settings.watch;
        let accounts: HashMap<_, _> = accounts.iter().map(|a| (a.id, a)).collect();
        let mut observed = Vec::new();
        for sample in &scan.samples {
            let (age, hung) = self.ages.see(sample.key, sample.responding);
            if self.closing.contains(&sample.key) {
                continue;
            }
            let log = log_of(sample.key);
            let client = self.clients.get(&sample.key);
            let account = client.and_then(|c| c.account);
            // Only its own log, by tracker ID, can say that it never joined.
            let unjoined = client
                .and_then(|c| c.tracker)
                .filter(|tracker| self.started_here.contains(tracker))
                .zip(log)
                .is_some_and(|(tracker, log)| {
                    let left = matches!(
                        log.state.connection,
                        ConnectionState::Exited { .. }
                            | ConnectionState::Disconnected {
                                code: Some(CLIENT_LEFT),
                                ..
                            }
                    );
                    log.state.tracker == Some(tracker) && !log.state.joined && !left
                });
            let restart_hours = account.and_then(|id| {
                let known = accounts.get(&id)?;
                let hours = known.restart.hours(watch.restart_every_hours)?;
                let quiet = known.policy.quiet_hours;
                let start_now = !scan.queue_paused
                    && !scan.queue_busy
                    && !known.held
                    && !quiet.is_some_and(|quiet| quiet.contains(now.local.time()))
                    && (multi_instance(&settings.launch) || !self.others_run(id))
                    && self.goal_of(id).is_some();
                start_now.then_some(hours)
            });
            let exempt = account
                .and_then(|id| accounts.get(&id))
                .is_some_and(|known| known.exempt);
            observed.push(Observed {
                sample,
                exempt,
                connection: log.map(|log| &log.state.connection),
                since: log.and_then(|log| log.since),
                tracked: account.is_some(),
                age,
                hung,
                unjoined,
                restart_hours,
            });
        }

        let awake = self.ages.now();
        let together = watch.enabled && watch.timed_close && watch.timed_close_all;
        let close_all = due(
            &mut self.closed_all,
            together.then_some(watch.timed_close_after),
            awake,
        );
        let ready = self
            .memory_closed
            .is_none_or(|at| awake - at >= watch.memory_cooldown);
        let pc = Pc {
            memory_load: scan.memory_load.filter(|_| ready),
            close_all,
        };
        let closes = rules::evaluate(watch, &observed, self.since, now.local, &pc);
        if due(&mut self.minimised, watch.minimise_every, awake) {
            let windows = scan.samples.iter().filter(|s| {
                !s.is_tray && s.window_title.is_some() && closes.iter().all(|c| c.process != s.key)
            });
            plan.minimise = windows.map(|s| s.key).collect();
        }

        for close in closes {
            let account = self.account_of(close.process);
            let known = account.and_then(|id| accounts.get(&id));
            if let Some(known) = known {
                self.relaunch.closed_by_rule(
                    known.id,
                    close.process,
                    close.reason,
                    &known.policy,
                    now,
                );
            }
            plan.rules.push((close.process, account, close.reason));
            let reason = close.reason.to_string();
            if let Some(client) = self.clients.get_mut(&close.process)
                && let Some(last) = &mut client.last
            {
                last.last_error = Some(reason.clone());
                plan.events.push(Event::Instance {
                    instance: last.clone(),
                });
            }
            let whose = known.map_or_else(
                || "A client".to_owned(),
                |known| format!("{}'s client", known.name),
            );
            let said = format!("{whose} was closed. {reason}.");
            if matches!(close.reason, CloseReason::MemoryLoad { .. }) {
                self.memory_closed = Some(awake);
            }
            let restart = matches!(close.reason, CloseReason::TimedRestart { .. });
            match account
                .filter(|_| restart)
                .and_then(|id| Some((id, self.goal_of(id)?)))
            {
                Some((id, goal)) => {
                    self.restarting.insert(id);
                    plan.restart.push((close.process, said, id, goal));
                }
                None => plan.close.push((close.process, said)),
            }
        }
    }

    fn decide(&mut self, settings: &Settings, accounts: &[Watched], now: Now, plan: &mut Plan) {
        let before = std::mem::take(&mut self.waiting);
        for Watched {
            id,
            policy,
            held,
            name,
            ..
        } in accounts
        {
            if *held {
                // Forgotten, so that it does not start later of its own accord.
                self.relaunch.forget(*id);
                continue;
            }
            // Without multi-instance a relaunch would close whatever else runs.
            let in_the_way = !multi_instance(&settings.launch)
                && self
                    .clients
                    .values()
                    .any(|c| c.account != Some(*id) && !c.tray);
            if in_the_way {
                continue;
            }
            let attempts = self.relaunch.attempts(*id);
            let status = match self.relaunch.decide(*id, policy, now) {
                Decision::Idle => continue,
                Decision::Relaunch { .. } => {
                    match self.goal_of(*id) {
                        Some(goal) => plan.relaunch.push((*id, goal)),
                        None => plan.events.push(Event::Notice {
                            severity: Severity::Warning,
                            message: format!(
                                "{name} was lost and Suigin does not know which game it was in."
                            ),
                            next_step: Some("Launch the account by hand.".to_owned()),
                        }),
                    }
                    continue;
                }
                Decision::Wait { until } => RelaunchStatus::Waiting {
                    attempt: attempts + 1,
                    limit: policy.max_attempts,
                    until,
                },
                Decision::QuietHours => RelaunchStatus::QuietHours,
                Decision::GaveUp { reason } => {
                    let status = RelaunchStatus::GaveUp { attempts };
                    if before.get(id) != Some(&status) {
                        plan.events.push(Event::Notice {
                            severity: Severity::Warning,
                            message: reason,
                            next_step: Some("Launch the account by hand to try again.".to_owned()),
                        });
                    }
                    status
                }
            };
            self.waiting.insert(*id, status);
        }
        for (&account, status) in &self.waiting {
            if before.get(&account) != Some(status) {
                plan.events.push(Event::Relaunch {
                    account,
                    status: Some(status.clone()),
                });
            }
        }
        for &account in before.keys() {
            if !self.waiting.contains_key(&account) {
                plan.events.push(Event::Relaunch {
                    account,
                    status: None,
                });
            }
        }
    }

    /// Where the account was sent, or after a restart of this app, where its
    /// client says it is.
    pub fn goal_of(&self, account: AccountId) -> Option<Goal> {
        self.goals.get(&account).cloned().or_else(|| {
            let mut clients = self.clients.values();
            let place = clients
                .find(|c| c.account == Some(account))?
                .last
                .as_ref()?
                .place?;
            Some(Goal {
                target: JoinTarget::Place { place },
                window: None,
                group: None,
            })
        })
    }
}
