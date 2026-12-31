//! What the settings ask of running clients: a window size, a name in the
//! title, fewer processors, no sound. Also the order "Arrange windows" fills
//! the grid in, and closing the client in front.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ram_core::account::Account;
use ram_core::instance::{InstanceSnapshot, ProcessKey, WindowRect};
use ram_core::settings::Settings;
use ram_core::system::{GridOrder, SystemSettings};
use ram_core::traits::{ProcessControl, ProcessSample, VaultData};
use ram_core::tuning::{ClientTuning, Cpu};
use ram_core::{AccountId, Event, Severity, WatchError};
use ram_watch::layout::{self, Grid};

use super::{Clients, blocking, lock};
use crate::watch::Tracked;
use crate::{Engine, EngineError, store};

/// Marks what Suigin added to a window title. It is invisible, and Roblox does
/// not use it, so the title before it is the client's own even after a restart
/// of Suigin.
const MARK: char = '\u{2063}';

/// Takes our addition off every title, so that whatever judges titles sees the
/// client's own. Returns the titles as the windows have them.
pub(super) fn own_titles(samples: &mut [ProcessSample]) -> Vec<(ProcessKey, String)> {
    let mut shown = Vec::new();
    for sample in samples.iter_mut().filter(|s| !s.is_tray) {
        let Some(title) = &mut sample.window_title else {
            continue;
        };
        shown.push((sample.key, title.clone()));
        if let Some(at) = title.find(MARK) {
            title.truncate(at);
        }
    }
    shown
}

/// What was last done with one audio session.
#[derive(Clone, Copy)]
struct Dealt {
    /// Whether it was to be muted then.
    wanted: bool,
    /// We muted it.
    ours: bool,
}

/// What was last asked of Windows about one client's processors.
#[derive(Clone, PartialEq, Eq)]
enum Applied {
    /// Its own limit, or the default, as the `slot`-th client to take one.
    Fixed { limit: u32, slot: usize },
    /// An even share of the processors of the group it plays in.
    Split { limit: u32, first: usize },
}

#[derive(Default)]
pub(super) struct State {
    /// Windows that had their one chance to be sized.
    sized: HashSet<ProcessKey>,
    /// What was last asked of each client's processors.
    limited: HashMap<ProcessKey, Applied>,
    /// Audio sessions already dealt with. Each is changed once per change of
    /// the setting: what the user does in the Windows mixer stands.
    heard: HashMap<ProcessKey, HashMap<String, Dealt>>,
    /// Windows whose buttons were taken away.
    unbuttoned: HashSet<ProcessKey>,
    /// Read from disk at first use.
    muted_apps: Option<HashSet<String>>,
    told_cpu: bool,
    told_mute: bool,
}

/// What an account asks of its client.
struct Wanted {
    username: String,
    alias: String,
    saved_window: bool,
    cpu_limit: Option<u32>,
    /// The group whose processors its clients share evenly, when it plays in
    /// one that splits them and has no limit of its own.
    split: Option<String>,
    mute: bool,
}

struct Job {
    processes: Arc<dyn ProcessControl>,
    tuning: Option<Arc<dyn ClientTuning>>,
    settings: SystemSettings,
    hide_usernames: bool,
    tracked: Vec<Tracked>,
    wanted: HashMap<AccountId, Wanted>,
    titles: Vec<(ProcessKey, String)>,
    alive: HashSet<ProcessKey>,
}

fn notice(message: &str, next_step: &str) -> Event {
    Event::Notice {
        severity: Severity::Warning,
        message: message.to_owned(),
        next_step: Some(next_step.to_owned()),
    }
}

/// The logical processors, one per core before a second one on any core.
fn ranked_cpus(cpus: &[Cpu]) -> Vec<u32> {
    let mut seen: HashMap<u32, u32> = HashMap::new();
    let mut ranked: Vec<_> = cpus
        .iter()
        .map(|cpu| {
            let sibling = seen.entry(cpu.core).or_default();
            *sibling += 1;
            (*sibling, cpu.core, cpu.id)
        })
        .collect();
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, _, id)| id).collect()
}

/// The processors for the client that takes share `slot`: one per core before a
/// second one on any core, and the next client goes on where this one ends.
/// Empty, which is no limit, when `limit` leaves none out.
fn share(ranked: &[u32], limit: u32, slot: usize) -> Vec<u32> {
    let limit = limit as usize;
    if limit >= ranked.len() {
        return Vec::new();
    }
    let first = (slot * limit) % ranked.len();
    (0..limit)
        .map(|i| ranked[(first + i) % ranked.len()])
        .collect()
}

/// The even share of `total` processors for the client at `at` of `count`, and
/// where its share starts: every client gets the same, the first few one more.
fn split_share(total: usize, count: usize, at: usize) -> (usize, usize) {
    if total == 0 || count == 0 {
        return (0, 0);
    }
    let base = total / count;
    let extra = total % count;
    let limit = (base + usize::from(at < extra)).max(1);
    let first: usize = (0..at)
        .map(|i| (base + usize::from(i < extra)).max(1))
        .sum();
    (limit, first)
}

/// The logical processors, ranked, read once and kept.
fn ranks<'a>(
    tuning: &dyn ClientTuning,
    cpus: &'a mut Option<Result<Vec<u32>, ()>>,
) -> Result<&'a [u32], ()> {
    let read = cpus.get_or_insert_with(|| {
        tuning
            .cpus()
            .map(|all| ranked_cpus(&all))
            .map_err(|error| tracing::warn!(%error, "the processors could not be read"))
    });
    read.as_deref().map_err(|_| ())
}

impl State {
    fn size_windows(&mut self, job: &Job) -> Result<(), WatchError> {
        let new: Vec<_> = job
            .tracked
            .iter()
            .filter(|c| c.new && !self.sized.contains(&c.process))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let monitors = job.processes.monitors()?;
        for client in new {
            // Gone or without a window yet: another time.
            let Ok(rect) = job.processes.window_rect(client.process) else {
                continue;
            };
            // Minimised windows are off every monitor. They wait.
            let on_screen = |m: &WindowRect| {
                rect.x < m.x.saturating_add_unsigned(m.width)
                    && m.x < rect.x.saturating_add_unsigned(rect.width)
                    && rect.y < m.y.saturating_add_unsigned(m.height)
                    && m.y < rect.y.saturating_add_unsigned(rect.height)
            };
            if !monitors.iter().any(on_screen) {
                continue;
            }
            self.sized.insert(client.process);
            // A saved position, with the size that goes with it, wins.
            let saved = client
                .account
                .and_then(|id| job.wanted.get(&id))
                .is_some_and(|w| w.saved_window)
                || client.placed;
            let Some(size) = job.settings.window_size else {
                continue;
            };
            if saved {
                continue;
            }
            if let Some(to) = layout::resized(rect, size, &monitors)
                && let Err(error) = job.processes.move_window(client.process, to)
            {
                tracing::warn!(%error, "a window was not sized");
            }
        }
        Ok(())
    }

    fn name_windows(&self, job: &Job, tuning: &dyn ClientTuning) {
        for (process, shown) in &job.titles {
            let own = shown.split(MARK).next().unwrap_or_default();
            let account = job
                .tracked
                .iter()
                .find(|c| c.process == *process)
                .and_then(|c| job.wanted.get(&c.account?));
            let name = account
                .filter(|_| job.settings.name_in_title)
                .map(|a| {
                    if job.hide_usernames {
                        &a.alias
                    } else {
                        &a.username
                    }
                })
                .filter(|name| !name.is_empty());
            let title = match name {
                Some(name) => format!("{own}{MARK} - {name}"),
                None => own.to_owned(),
            };
            // One that does not take it is tried again at the next scan.
            if title != *shown
                && let Err(error) = tuning.set_title(*process, &title)
            {
                tracing::debug!(%error, "a window title was not changed");
            }
        }
    }

    // shortcut: buttons taken away before Suigin restarted or was closed stay
    // away until that client restarts; upgrade when users ask.
    fn window_buttons(&mut self, job: &Job, tuning: &dyn ClientTuning) {
        let hide = job.settings.hide_window_buttons;
        for client in &job.tracked {
            let process = client.process;
            if !hide && !self.unbuttoned.contains(&process) {
                continue;
            }
            // Asked every scan while hidden: leaving full screen brings them back.
            match tuning.window_buttons(process, !hide) {
                Ok(true) if hide => {
                    self.unbuttoned.insert(process);
                }
                Ok(true) => {
                    self.unbuttoned.remove(&process);
                }
                // In full screen, or so already: put back at a later scan.
                Ok(false) => {}
                Err(error) => tracing::debug!(%error, "the window buttons were not changed"),
            }
        }
    }

    // shortcut: a limit set before Suigin restarted is not lifted by switching
    // the setting off, only by restarting that client; upgrade when users ask.
    fn limit_cpus(&mut self, job: &Job, tuning: &dyn ClientTuning, events: &mut Vec<Event>) {
        // The clients of each group that share its processors, in a fixed order.
        let mut sharing: HashMap<&str, Vec<ProcessKey>> = HashMap::new();
        for client in &job.tracked {
            let group = client
                .account
                .and_then(|id| job.wanted.get(&id))
                .and_then(|w| w.split.as_deref());
            if let Some(group) = group {
                sharing.entry(group).or_default().push(client.process);
            }
        }
        for list in sharing.values_mut() {
            list.sort_by_key(|key| (key.pid, key.started));
        }
        let mut cpus: Option<Result<Vec<u32>, ()>> = None;
        for client in &job.tracked {
            let Some(account) = client.account.and_then(|id| job.wanted.get(&id)) else {
                continue;
            };
            let applied = self.limited.get(&client.process).cloned();
            let want = if let Some(group) = account.split.as_deref() {
                let list = sharing.get(group).map_or(&[][..], Vec::as_slice);
                let at = list
                    .iter()
                    .position(|key| *key == client.process)
                    .unwrap_or(0);
                let total = ranks(tuning, &mut cpus).map_or(0, <[u32]>::len);
                let (limit, first) = split_share(total, list.len(), at);
                Some(Applied::Split {
                    limit: u32::try_from(limit).unwrap_or(u32::MAX),
                    first,
                })
            } else if let Some(limit) = account.cpu_limit {
                let slot = match applied {
                    Some(Applied::Fixed { slot, .. }) => slot,
                    _ => {
                        let taken: HashSet<usize> = self
                            .limited
                            .values()
                            .filter_map(|a| match a {
                                Applied::Fixed { slot, .. } => Some(*slot),
                                Applied::Split { .. } => None,
                            })
                            .collect();
                        (0..).find(|slot| !taken.contains(slot)).unwrap_or(0)
                    }
                };
                Some(Applied::Fixed { limit, slot })
            } else {
                None
            };
            if want == applied {
                continue;
            }
            let done = match &want {
                None => tuning.limit_cpus(client.process, &[]),
                Some(Applied::Fixed { limit, slot }) => match ranks(tuning, &mut cpus) {
                    Ok(ranked) => tuning.limit_cpus(client.process, &share(ranked, *limit, *slot)),
                    Err(()) => Err(WatchError::AccessDenied),
                },
                Some(Applied::Split { limit, first }) => match ranks(tuning, &mut cpus) {
                    Ok(ranked) => {
                        let limit = *limit as usize;
                        let ids: Vec<u32> = if limit == 0 || limit >= ranked.len() {
                            Vec::new()
                        } else {
                            (0..limit)
                                .map(|i| ranked[(first + i) % ranked.len()])
                                .collect()
                        };
                        tuning.limit_cpus(client.process, &ids)
                    }
                    Err(()) => Err(WatchError::AccessDenied),
                },
            };
            // Noted even after a failure, so that it is not tried every scan.
            match want {
                Some(want) => {
                    self.limited.insert(client.process, want);
                }
                None => {
                    self.limited.remove(&client.process);
                }
            }
            if let Err(error) = done {
                tracing::warn!(%error, "the CPU limit was not set");
                if !std::mem::replace(&mut self.told_cpu, true) {
                    events.push(notice(
                        "The CPU limit could not be set for a client.",
                        "The client runs without it. Restart it to try again.",
                    ));
                }
            }
        }
    }

    fn mute(&mut self, job: &Job, tuning: &dyn ClientTuning, events: &mut Vec<Event>) {
        let apps = self.muted_apps.get_or_insert_with(|| tuning.muted_apps());
        let before = apps.clone();
        let wants: HashMap<u32, (ProcessKey, bool)> = job
            .tracked
            .iter()
            .filter_map(|c| {
                let wanted = job.wanted.get(&c.account?)?.mute;
                Some((c.process.pid, (c.process, wanted)))
            })
            .collect();
        // Once muting is involved every client is looked at, so that a mute of
        // the user's own is not later taken for one Windows carried over.
        let involved = !apps.is_empty()
            || wants.values().any(|(_, wanted)| *wanted)
            || self
                .heard
                .values()
                .any(|h| h.values().any(|d| d.wanted || d.ours));
        if !involved || wants.is_empty() {
            return;
        }
        let pids: Vec<u32> = wants.keys().copied().collect();
        // Apps that a session no longer needs remembered.
        let mut released = HashSet::new();
        let mut failed = false;
        match tuning.audio(&pids) {
            Err(error) => {
                tracing::warn!(%error, "the audio sessions could not be read");
                failed = true;
            }
            Ok(sessions) => {
                for session in sessions {
                    let Some(&(process, wanted)) = wants.get(&session.pid) else {
                        continue;
                    };
                    let heard = self.heard.entry(process).or_default();
                    let dealt = heard.get(&session.id).copied();
                    let first = dealt.is_none_or(|d| d.wanted != wanted);
                    // Muted by us now, or remembered by Windows from an earlier
                    // client.
                    let ours = dealt
                        .map_or_else(|| session.muted && apps.contains(&session.app), |d| d.ours);
                    let change = if wanted {
                        (first && !session.muted).then_some(true)
                    } else {
                        (first && ours && session.muted).then_some(false)
                    };
                    let done = change.map(|muted| tuning.set_mute(&session, muted));
                    if let Some(Err(error)) = &done {
                        tracing::warn!(%error, "a client's sound was not changed");
                        failed = true;
                    }
                    let changed = matches!(done, Some(Ok(())));
                    let ours = if wanted {
                        ours || changed
                    } else {
                        ours && !first
                    };
                    if ours {
                        apps.insert(session.app.clone());
                    } else if !wanted && first && (changed || !session.muted) {
                        released.insert(session.app.clone());
                    }
                    heard.insert(session.id, Dealt { wanted, ours });
                }
            }
        }
        // While another client is muted by us, Windows still remembers it.
        if !self.heard.values().any(|h| h.values().any(|d| d.ours)) {
            apps.retain(|app| !released.contains(app));
        }
        if *apps != before {
            tuning.remember_muted(apps);
        }
        if failed && !std::mem::replace(&mut self.told_mute, true) {
            events.push(notice(
                "A client could not be muted or unmuted.",
                "Use the Windows volume mixer for it.",
            ));
        }
    }

    fn tend(&mut self, job: &Job) -> Result<Vec<Event>, WatchError> {
        self.sized.retain(|key| job.alive.contains(key));
        self.limited.retain(|key, _| job.alive.contains(key));
        self.heard.retain(|key, _| job.alive.contains(key));
        self.unbuttoned.retain(|key| job.alive.contains(key));
        let mut events = Vec::new();
        if let Some(tuning) = &job.tuning {
            self.name_windows(job, &**tuning);
            self.window_buttons(job, &**tuning);
            self.limit_cpus(job, &**tuning, &mut events);
            self.mute(job, &**tuning, &mut events);
        }
        self.size_windows(job)?;
        Ok(events)
    }
}

fn wanted(
    data: &VaultData,
    account: &Account,
    window_in_goal: bool,
    group: Option<&str>,
) -> Wanted {
    let system = &data.settings.system;
    // A limit of its own wins; then a group that splits its processors; then
    // the default. 0 is no limit at all.
    let split = match account.client.cpu_limit {
        Some(_) => None,
        None => group
            .filter(|name| {
                data.grouping
                    .config(name)
                    .is_some_and(|c| c.split_processors)
            })
            .map(str::to_owned),
    };
    let cpu_limit = match account.client.cpu_limit {
        Some(0) => None,
        Some(limit) => Some(limit),
        None if split.is_some() => None,
        None => system.cpu_limit.filter(|&n| n > 0),
    };
    Wanted {
        username: account.username.clone(),
        alias: account.alias.clone(),
        saved_window: account.window.is_some() || window_in_goal,
        cpu_limit,
        split,
        mute: account.client.muted(system),
    }
}

/// Sorts for the grid. Clients of no account go last, as they were.
fn sort(running: &mut [InstanceSnapshot], order: GridOrder, accounts: &[Account]) {
    let account = |s: &InstanceSnapshot| {
        let id = s.account?;
        accounts.iter().enumerate().find(|(_, a)| a.id == id)
    };
    match order {
        GridOrder::Started => {}
        GridOrder::Manual => running.sort_by_key(|s| account(s).map_or(usize::MAX, |(at, _)| at)),
        GridOrder::Name => running.sort_by_cached_key(|s| {
            let name = account(s).map(|(_, a)| a.label().to_lowercase());
            (name.is_none(), name)
        }),
        GridOrder::LastUsed => {
            running.sort_by_key(|s| std::cmp::Reverse(account(s).and_then(|(_, a)| a.last_used)))
        }
    }
}

/// The settings and what the grid needs of the accounts.
pub(super) fn grid_of(
    running: &mut [InstanceSnapshot],
    settings: &Settings,
    accounts: &[Account],
) -> Grid {
    sort(running, settings.system.order, accounts);
    Grid::from(&settings.system)
}

impl Engine {
    /// Gives the engine the calls for titles, CPU sets and sound. Without them
    /// those settings do nothing.
    pub fn tune_with(&self, tuning: Arc<dyn ClientTuning>) {
        if let Some(clients) = &self.clients {
            // Given once, at start.
            let _ = clients.tuning.set(tuning);
        }
    }

    /// Closes the client whose window is in front, and nothing else.
    pub async fn close_foreground_client(&self) -> Result<(), EngineError> {
        let clients = self.clients()?;
        let Some(tuning) = clients.tuning.get() else {
            return Ok(());
        };
        let Some(pid) = tuning.foreground() else {
            return Ok(());
        };
        let ours = self
            .instances()?
            .into_iter()
            .find(|c| c.process.pid == pid && c.account.is_some());
        match ours {
            Some(client) => self.close_client(client.process).await,
            None => Ok(()),
        }
    }

    /// Idle and total processor time, and the share of memory in use.
    pub(crate) async fn pc_reading(&self) -> Option<((u64, u64), u8)> {
        let clients = self.clients.as_ref()?;
        let tuning = Arc::clone(clients.tuning.get()?);
        let processes = Arc::clone(&clients.processes);
        blocking(move || Some((tuning.pc_times().ok()?, processes.memory_load().ok()?)))
            .await
            .ok()?
    }

    /// After a scan: whatever the settings ask of the clients found.
    pub(super) async fn tend_clients(
        &self,
        clients: &Clients,
        titles: Vec<(ProcessKey, String)>,
        alive: HashSet<ProcessKey>,
        any_client: bool,
    ) -> Result<(), EngineError> {
        let tracked = lock(&clients.watch).tracked();
        let (goals, groups) = {
            let watch = lock(&clients.watch);
            let mut goals = HashSet::new();
            let mut groups: HashMap<AccountId, String> = HashMap::new();
            for id in tracked.iter().filter_map(|c| c.account) {
                if let Some(goal) = watch.goal_of(id) {
                    if goal.window.is_some() {
                        goals.insert(id);
                    }
                    if let Some(group) = goal.group {
                        groups.insert(id, group);
                    }
                }
            }
            (goals, groups)
        };
        let (settings, wanted) = self.store.read(|data| {
            let wanted = tracked.iter().filter_map(|c| {
                let account = &store::find(data, c.account?)?.account;
                let group = groups.get(&account.id).map(String::as_str);
                Some((
                    account.id,
                    wanted(data, account, goals.contains(&account.id), group),
                ))
            });
            (data.settings.clone(), wanted.collect())
        })?;
        let job = Job {
            processes: Arc::clone(&clients.processes),
            tuning: clients.tuning.get().cloned(),
            settings: settings.system,
            hide_usernames: settings.general.hide_usernames,
            tracked,
            wanted,
            titles,
            alive,
        };
        let state = Arc::clone(&clients.system);
        let launcher = Arc::clone(&clients.launcher);
        let events = blocking(move || {
            launcher.settle(any_client);
            lock(&state).tend(&job)
        })
        .await??;
        for event in events {
            self.emit(event);
        }
        Ok(())
    }
}
