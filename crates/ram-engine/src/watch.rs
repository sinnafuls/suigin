//! What the engine knows about running clients, and what each scan means.
//! Nothing here does I/O.

use std::collections::{HashMap, HashSet};

use ram_core::clock::Now;
use ram_core::instance::{
    ConnectionState, InstanceSnapshot, ProcessKey, RelaunchPolicy, RelaunchStatus, WindowRect,
};
use ram_core::settings::Settings;
use ram_core::traits::ProcessSample;
use ram_core::{AccountId, BrowserTrackerId, Event, JoinTarget, Severity};
use ram_watch::logs::{LogSnapshot, exit_state, match_logs};
use ram_watch::relaunch::{Decision, RelaunchTracker};
use ram_watch::rules::{self, Observed, START_GRACE};
use time::OffsetDateTime;

use crate::clients::multi_instance;

struct Client {
    account: Option<AccountId>,
    tracker: Option<BrowserTrackerId>,
    tray: bool,
    /// `None` until a scan has seen it.
    last: Option<InstanceSnapshot>,
}

/// The facts one scan collected.
pub(crate) struct Scan {
    /// Clients known when the scan began. Only these can have ended: one that
    /// started during the scan may be missing from `samples`.
    pub known: Vec<ProcessKey>,
    pub samples: Vec<ProcessSample>,
    pub logs: Vec<LogSnapshot>,
}

/// What the vault says about an account.
pub(crate) struct Watched {
    pub id: AccountId,
    pub policy: RelaunchPolicy,
    /// The account's state forbids starting it without being asked.
    pub held: bool,
    /// Of its last launch, so clients are recognised after a restart.
    pub tracker: Option<BrowserTrackerId>,
}

#[derive(Default)]
pub(crate) struct Plan {
    pub events: Vec<Event>,
    pub close: Vec<ProcessKey>,
    pub relaunch: Vec<(AccountId, Goal)>,
    pub place: Vec<(ProcessKey, WindowRect)>,
}

/// What an account was last launched for.
#[derive(Clone)]
pub(crate) struct Goal {
    pub target: JoinTarget,
    /// Overrides the position saved with the account.
    pub window: Option<WindowRect>,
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
        }
    }

    pub fn has_client(&self, account: AccountId) -> bool {
        self.clients.values().any(|c| c.account == Some(account))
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
        self.relaunch.forget(account);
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
        }
    }

    pub fn relaunch_failed(&mut self, account: AccountId, now: Now) {
        self.relaunch.launch_failed(account, now);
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
        }
        let policies: HashMap<_, _> = accounts.iter().map(|a| (a.id, &a.policy)).collect();

        let mut trackers: HashMap<_, _> = scan.samples.iter().map(|s| (s.key, None)).collect();
        trackers.extend(self.clients.iter().map(|(key, c)| (*key, c.tracker)));
        let processes: Vec<_> = trackers.into_iter().collect();
        let matched = match_logs(&processes, &scan.logs);
        let log_of = |key: ProcessKey| matched.get(&key).map(|&index| &scan.logs[index]);

        self.ended(scan, &policies, log_of, now, &mut plan);
        self.running(scan, &policies, log_of, now, &mut plan);
        self.enforce(scan, settings, &policies, log_of, now, &mut plan);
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
            let Some(client) = self.clients.remove(&key) else {
                continue;
            };
            self.positions.remove(&key);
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
            let last_error = match &connection {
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
        policies: &HashMap<AccountId, &RelaunchPolicy>,
        log_of: impl Fn(ProcessKey) -> Option<&'a LogSnapshot>,
        now: Now,
        plan: &mut Plan,
    ) {
        let observed: Vec<_> = scan
            .samples
            .iter()
            .filter(|sample| !self.closing.contains(&sample.key))
            .map(|sample| Observed {
                sample,
                connection: log_of(sample.key).map(|log| &log.state.connection),
                since: log_of(sample.key).and_then(|log| log.since),
            })
            .collect();
        for close in rules::evaluate(&settings.watch, &observed, self.since, now.local) {
            let account = self.account_of(close.process);
            if let Some(account) = account
                && let Some(policy) = policies.get(&account)
            {
                self.relaunch
                    .closed_by_rule(account, close.process, close.reason, policy, now);
            }
            plan.events.push(Event::Notice {
                severity: Severity::Info,
                message: format!("A client was closed. {}.", close.reason),
                next_step: None,
            });
            plan.close.push(close.process);
        }
    }

    fn decide(&mut self, settings: &Settings, accounts: &[Watched], now: Now, plan: &mut Plan) {
        let before = std::mem::take(&mut self.waiting);
        for Watched {
            id, policy, held, ..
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
                        None => tracing::warn!(account = %id, "nowhere to relaunch to"),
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
            })
        })
    }
}
