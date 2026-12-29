//! Place lists, the timed switch, the completion webhook and removing finished
//! accounts. A child of `clients`, which holds the queue and the watcher.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ram_core::history::HistoryKind;
use ram_core::instance::{ConnectionState, ProcessKey};
use ram_core::schedule::{
    CompletionReport, ListEnd, ListOwner, PlaceEntry, PlaceList, Schedules,
    disconnect_stops_schedule, may_switch_to, stops_schedule,
};
use ram_core::traits::VaultData;
use ram_core::{
    AccountId, ApiError, Event, JoinTarget, LaunchError, SecretString, Severity, StateKind,
};
use time::UtcOffset;

use super::{Clients, Goal, Start, lock, multi_instance};
use crate::{Engine, EngineError, Notifier, store};

/// How long to wait before looking again when nothing could be switched to.
const LOOK_AGAIN: Duration = Duration::from_secs(5 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// How often the progress of running turns is written.
const KEEP_EVERY: Duration = Duration::from_secs(60);

/// What one group's timed switch has seen. `active` and `ran` are also kept in
/// the vault, on [`ram_core::schedule::GroupSwitch`].
#[derive(Default)]
struct Run {
    /// The account whose turn it is.
    active: Option<AccountId>,
    /// Switched to and not seen running yet.
    target: Option<AccountId>,
    /// How long the turn has lasted, awake.
    ran: Duration,
    /// Awake time at the last look.
    seen: Duration,
    look_at: Duration,
    noticed: bool,
}

#[derive(Default)]
pub(crate) struct State {
    runs: Mutex<HashMap<String, Run>>,
    /// Awake time when progress was last written.
    kept_at: Mutex<Duration>,
    /// One switch at a time, whether timed or asked for.
    switching: tokio::sync::Mutex<()>,
    pub(crate) notifier: OnceLock<Arc<dyn Notifier>>,
    /// A failed completion webhook is said once until one works again.
    hook_failed: AtomicBool,
    /// Set by the window app only: a command that watches clients for a while
    /// must not switch accounts.
    timed: AtomicBool,
}

/// What an account looks like to the switch.
struct Member {
    id: AccountId,
    state: StateKind,
    signed_in: bool,
    /// Its running client counts for this group.
    here: bool,
}

/// Why nothing was switched.
pub(super) enum Held {
    /// Passing: look again at the next scan, and say nothing.
    Wait(&'static str),
    /// Nobody to switch to.
    Nobody(&'static str),
}

impl Held {
    fn why(&self) -> &'static str {
        match self {
            Self::Wait(why) | Self::Nobody(why) => why,
        }
    }
}

const NOTHING_LEFT: &str = "Every place on the list is done. Nothing was started.";
const END_REACHED: &str =
    "The end of the list is reached and it does not wrap. Nothing was started.";

fn refused(why: &'static str) -> EngineError {
    ApiError::InvalidInput(why).into()
}

/// The accounts of a group, or all of them, that may be closed and started by
/// themselves: a protected one is not among them.
fn members(data: &VaultData, group: Option<&str>) -> Vec<Member> {
    let of_group = data.accounts.iter();
    let of_group = of_group.filter(|r| !r.account.protected);
    let of_group = of_group.filter(|r| group.is_none_or(|g| r.account.is_in(g)));
    of_group
        .map(|r| Member {
            id: r.account.id,
            state: r.account.state.kind,
            signed_in: r.cookie.is_some(),
            here: group.is_none_or(|g| r.account.rule_groups().any(|have| have == g)),
        })
        .collect()
}

/// Where a switch sends the account: its own list, else the group's, else the
/// one for all accounts, else its game in the group, else its saved game, else
/// where the account before it was. `None` when a list that applies has nothing left, or there is nothing to go by.
pub(crate) fn target_of(
    data: &VaultData,
    id: AccountId,
    group: &str,
    before: Option<&JoinTarget>,
) -> Option<JoinTarget> {
    let account = &store::find(data, id)?.account;
    let owners = [
        ListOwner::Account(id),
        ListOwner::Group(group.to_owned()),
        ListOwner::Global,
    ];
    let lists = owners.iter().filter_map(|o| data.schedules.list(o));
    let mut lists = lists.filter(|l| !l.places.is_empty());
    if let Some(list) = lists.next() {
        return list.current().ok().map(|at| list.places[at].target.clone());
    }
    let config = data.grouping.config(group);
    let here = config.and_then(|c| c.places.get(&id));
    here.or(account.saved_target.as_ref()).or(before).cloned()
}

impl Engine {
    pub fn schedules(&self) -> Result<Schedules, EngineError> {
        self.store.read(|data| data.schedules.clone())
    }

    async fn edit_list(
        &self,
        owner: &ListOwner,
        edit: impl FnOnce(&mut PlaceList),
    ) -> Result<(), EngineError> {
        self.change(|data| edit(data.schedules.list_mut(owner)))
            .await
    }

    pub async fn add_places(
        &self,
        owner: &ListOwner,
        targets: Vec<JoinTarget>,
    ) -> Result<(), EngineError> {
        let entry = |target| PlaceEntry {
            target,
            done: false,
        };
        self.edit_list(owner, |list| {
            list.places.extend(targets.into_iter().map(entry));
        })
        .await
    }

    pub async fn set_place_done(
        &self,
        owner: &ListOwner,
        index: usize,
        done: bool,
    ) -> Result<(), EngineError> {
        self.edit_list(owner, |list| list.set_done(index, done))
            .await
    }

    pub async fn remove_place(&self, owner: &ListOwner, index: usize) -> Result<(), EngineError> {
        self.edit_list(owner, |list| list.remove(index)).await
    }

    pub async fn skip_place(&self, owner: &ListOwner) -> Result<(), EngineError> {
        self.edit_list(owner, PlaceList::skip).await
    }

    pub async fn set_list_wrap(&self, owner: &ListOwner, wrap: bool) -> Result<(), EngineError> {
        self.edit_list(owner, |list| list.wrap = wrap).await
    }

    /// The account a start from the list would use: the list's own, or the
    /// first of the group that is signed in, not finished and not running.
    pub fn list_account(&self, owner: &ListOwner) -> Result<Option<AccountId>, EngineError> {
        let group = match owner {
            ListOwner::Account(id) => return Ok(Some(*id)),
            ListOwner::Group(group) => Some(group.as_str()),
            ListOwner::Global => None,
        };
        let watch = &self.clients()?.watch;
        let all = self.store.read(|data| members(data, group))?;
        let watch = lock(watch);
        let mut free = all.into_iter().filter(|m| !watch.has_client(m.id));
        Ok(free
            .find(|m| m.signed_in && may_switch_to(m.state))
            .map(|m| m.id))
    }

    /// Launches the current unfinished place of the list, and says as whom.
    pub fn start_list(self: &Arc<Self>, owner: &ListOwner) -> Result<AccountId, EngineError> {
        let current = self.store.read(|data| {
            let list = data.schedules.list(owner).ok_or(ListEnd::AllDone)?;
            list.current().map(|at| list.places[at].target.clone())
        })?;
        let target = current.map_err(|end| match end {
            ListEnd::AllDone => refused(NOTHING_LEFT),
            ListEnd::Reached => refused(END_REACHED),
        })?;
        let account = self
            .list_account(owner)?
            .ok_or_else(|| refused("No account of this group is free to start."))?;
        self.launch(vec![(account, target)])?;
        Ok(account)
    }

    pub async fn set_group_switch(
        &self,
        group: &str,
        enabled: bool,
        hours: u32,
    ) -> Result<(), EngineError> {
        // Turning it on or off starts the count again.
        let before = self.schedules()?.switch(group).map(|s| s.enabled);
        let turned = before != Some(enabled);
        if turned {
            lock(&self.scheduled.runs).remove(group);
        }
        self.change(|data| {
            let switch = data.schedules.switch_mut(group);
            switch.enabled = enabled;
            switch.hours = hours.max(1);
            if turned {
                switch.forget_turn();
            }
            if enabled {
                switch.stopped = None;
            }
        })
        .await
    }

    /// Ends the group's schedule after a sign of Roblox's enforcement, or a
    /// failed launch, and says so. Another account is never started instead.
    pub(super) async fn stop_schedule(&self, group: &str, account: AccountId, why: &str) {
        let on = self.schedules().is_ok_and(|s| {
            let switch = s.switch(group);
            switch.is_some_and(|s| s.enabled)
        });
        if !on {
            return;
        }
        lock(&self.scheduled.runs).remove(group);
        let name = self.public_name(account);
        let reason = format!("{name}: {why}.");
        let saved = self
            .change(|data| {
                let switch = data.schedules.switch_mut(group);
                switch.enabled = false;
                switch.forget_turn();
                switch.stopped = Some(reason.clone());
            })
            .await;
        if let Err(error) = saved {
            self.warn(Severity::Error, &error);
        }
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message: format!(
                "The timed switch of {} stopped. {reason}",
                group_name(group)
            ),
            next_step: Some(
                "No other account was started. Check the account before you turn it on again."
                    .to_owned(),
            ),
        });
    }

    pub(super) fn rename_run(&self, old: &str, new: &str) {
        let mut runs = lock(&self.scheduled.runs);
        if let Some(run) = runs.remove(old) {
            runs.insert(new.to_owned(), run);
        }
    }

    /// Ends the schedules of every group the account is in.
    pub(super) async fn stop_schedules_of(&self, account: AccountId, why: &str) {
        let groups = self.store.read(|data| {
            let found = store::find(data, account);
            found.map(|r| r.account.groups().map(str::to_owned).collect::<Vec<_>>())
        });
        for group in groups.ok().flatten().unwrap_or_default() {
            self.stop_schedule(&group, account, why).await;
        }
    }

    /// Kicks and bans seen in the client logs.
    pub(super) async fn schedule_disconnects(&self, events: &[Event]) {
        for event in events {
            let Event::Instance { instance } = event else {
                continue;
            };
            let ConnectionState::Disconnected {
                code: Some(code), ..
            } = &instance.connection
            else {
                continue;
            };
            if let Some(why) = disconnect_stops_schedule(*code)
                && let Some(account) = instance.account
            {
                self.stop_schedules_of(account, why).await;
            }
        }
    }

    /// Notes a turn's progress for the next save. `true` when it is another
    /// account's turn than the one noted before.
    fn keep_turn(&self, group: &str, active: Option<AccountId>, ran: Duration) -> bool {
        let mut new_turn = false;
        self.store.stage_progress(|data| {
            let switches = &mut data.schedules.switches;
            let Some(switch) = switches.iter_mut().find(|s| s.group == group && s.enabled) else {
                return false;
            };
            if switch.active == active && switch.ran == ran {
                return false;
            }
            new_turn = switch.active != active;
            switch.active = active;
            switch.ran = ran;
            true
        });
        new_turn
    }

    async fn write_progress(&self) {
        if let Err(error) = self.store.save().await {
            self.warn(Severity::Error, &error);
        }
    }

    /// Lets the enabled timed switches run in this process.
    pub fn run_timed_switches(&self) {
        self.scheduled.timed.store(true, Ordering::SeqCst);
    }

    /// Looks at every enabled timed switch. `awake` is the watcher's count,
    /// which clock changes do not move and sleep does not add to.
    pub(super) async fn run_schedules(self: &Arc<Self>, clients: &Clients, awake: Duration) {
        if !self.scheduled.timed.load(Ordering::SeqCst) {
            return;
        }
        let _one = self.scheduled.switching.lock().await;
        let Ok(schedules) = self.schedules() else {
            return;
        };
        let enabled: Vec<_> = schedules
            .switches
            .into_iter()
            .filter(|s| s.enabled)
            .collect();
        lock(&self.scheduled.runs).retain(|group, _| enabled.iter().any(|s| s.group == *group));
        let mut new_turn = false;
        let any = !enabled.is_empty();
        for switch in enabled {
            let group = switch.group.as_str();
            let Ok(all) = self.store.read(|data| members(data, Some(group))) else {
                return;
            };
            let mut run = {
                let mut runs = lock(&self.scheduled.runs);
                runs.remove(group).unwrap_or_else(|| Run {
                    active: switch.active,
                    ran: switch.ran,
                    seen: awake,
                    ..Run::default()
                })
            };
            let running: HashMap<AccountId, u64> = {
                let watch = lock(&clients.watch);
                let newest = |m: &Member| {
                    let keys = watch.replaceable(m.id);
                    Some((m.id, keys.iter().map(|k| k.started).max()?))
                };
                // One that plays for another group is not this group's turn.
                all.iter().filter(|m| m.here).filter_map(newest).collect()
            };
            // A failed launch is heard where it happens: the state can be an
            // old one that the launch under way is about to clear.
            let kicked = kicked(clients);
            let stop = all.iter().find_map(|m| {
                if let Some((_, why)) = kicked.iter().find(|(id, _)| *id == m.id) {
                    return Some((m.id, *why));
                }
                let in_play = running.contains_key(&m.id)
                    || run.active == Some(m.id)
                    || run.target == Some(m.id);
                let counts = in_play && m.state != StateKind::LaunchFailed;
                Some((m.id, stops_schedule(m.state).filter(|_| counts)?))
            });
            if let Some((account, why)) = stop {
                self.stop_schedule(group, account, why).await;
                continue;
            }
            if run.target.is_some_and(|id| running.contains_key(&id)) {
                run.target = None;
            }
            let stages = clients.queue.stages();
            let queued = |id| stages.get(&id).is_some_and(|s| !s.is_final());
            let gone = run
                .active
                .is_none_or(|id| !running.contains_key(&id) && !queued(id));
            if gone && let Some((&id, _)) = running.iter().max_by_key(|(_, started)| **started) {
                if run.active != Some(id) {
                    run.ran = Duration::ZERO;
                    run.noticed = false;
                }
                run.active = Some(id);
                run.target = None;
            }
            let passed = awake.saturating_sub(run.seen);
            run.seen = awake;
            let playing = run.active.filter(|id| running.contains_key(id));
            if playing.is_some() {
                run.ran += passed;
            }
            // A met goal or a done mark ends the turn; the switch below does
            // the rest.
            let met = playing.is_some_and(|id| self.goal_was_met(id));
            let done = all
                .iter()
                .any(|m| playing == Some(m.id) && m.state == StateKind::Done);
            if let Some(from) = playing
                && (met || done || run.ran >= HOUR * switch.hours.max(1))
                && awake >= run.look_at
            {
                let reason = match (met, done) {
                    (true, _) => "goal_met",
                    (false, true) => "done",
                    (false, false) => "timer",
                };
                match self.switch(clients, group, from, reason, true).await {
                    Ok(next) => {
                        run = Run {
                            active: Some(next),
                            target: Some(next),
                            seen: awake,
                            ..Run::default()
                        };
                    }
                    Err(Held::Wait(_)) => {}
                    Err(Held::Nobody(why)) => {
                        run.look_at = awake + LOOK_AGAIN;
                        if !std::mem::replace(&mut run.noticed, true) {
                            self.emit(Event::Notice {
                                severity: Severity::Info,
                                message: format!("{} was not switched. {why}", group_name(group)),
                                next_step: Some(
                                    "The running client stays open. Suigin looks again later."
                                        .to_owned(),
                                ),
                            });
                        }
                    }
                }
            }
            // Stopped or switched off meanwhile: forget it.
            let on = self
                .schedules()
                .is_ok_and(|s| s.switch(group).is_some_and(|s| s.enabled));
            if on {
                new_turn |= self.keep_turn(group, run.active, run.ran);
                lock(&self.scheduled.runs).insert(switch.group.clone(), run);
            }
        }
        // Another account's turn is written at once, the time it has run now
        // and then.
        let due = {
            let mut kept_at = lock(&self.scheduled.kept_at);
            let due = new_turn || any && awake.saturating_sub(*kept_at) >= KEEP_EVERY;
            if due {
                *kept_at = awake;
            }
            due
        };
        if due {
            self.write_progress().await;
        }
    }

    /// Closes `from`'s client and queues the next account, but only when that
    /// account can start right away.
    pub(super) async fn switch(
        self: &Arc<Self>,
        clients: &Clients,
        group: &str,
        from: AccountId,
        reason: &'static str,
        timed: bool,
    ) -> Result<AccountId, Held> {
        let settings = self
            .settings()
            .map_err(|_| Held::Wait("Suigin is locked."))?;
        if clients.queue.is_paused() {
            return Err(Held::Wait("The launch queue is paused."));
        }
        let before = lock(&clients.watch).goal_of(from).map(|goal| goal.target);
        let stages = clients.queue.stages();
        let now = self.clock.wall().time();
        let candidates = self.store.read(|data| {
            let all = members(data, Some(group));
            let at = all.iter().position(|m| m.id == from).map_or(0, |at| at + 1);
            let order = all.iter().cycle().skip(at).take(all.len());
            let open = order.filter(|m| m.id != from && m.signed_in && may_switch_to(m.state));
            open.filter_map(|m| Some((m.id, target_of(data, m.id, group, before.as_ref())?)))
                .collect::<Vec<_>>()
        });
        let quiet = |id: AccountId| {
            let hours = self.store.read(|data| {
                let account = &store::find(data, id)?.account;
                data.grouping.relaunch_for(account).quiet_hours
            });
            hours.ok().flatten().is_some_and(|q| q.contains(now))
        };
        let candidates: Vec<_> = {
            let watch = lock(&clients.watch);
            let all = candidates.map_err(|_| Held::Wait("Suigin is locked."))?;
            let idle = |id: &AccountId| {
                !watch.has_client(*id) && stages.get(id).is_none_or(|s| s.is_final())
            };
            all.into_iter().filter(|(id, _)| idle(id)).collect()
        };
        if candidates.is_empty() {
            return Err(Held::Nobody(
                "No other account of the group can be started now.",
            ));
        }
        if timed && quiet(from) {
            return Err(Held::Wait("It is quiet hours."));
        }
        let next = candidates
            .into_iter()
            .find(|(id, _)| clients.queue.starts_at_once(*id) && !(timed && quiet(*id)));
        let Some((next, target)) = next else {
            return Err(Held::Wait("The next account cannot start right away."));
        };
        if multi_instance(&settings.launch) {
            if clients.hold(&settings.launch).is_err() {
                return Err(Held::Wait("Multi-instance is not available."));
            }
        } else if lock(&clients.watch).others_run(from) {
            return Err(Held::Wait("Another account's client is open."));
        }
        let processes: Vec<ProcessKey> = lock(&clients.watch).replaceable(from);
        for process in processes {
            // The user's own close: no relaunch follows it.
            if let Err(error) = self.close_client(process).await {
                self.warn(Severity::Warning, &error);
                return Err(Held::Wait("The running client could not be closed."));
            }
        }
        let goal = Goal {
            target,
            window: None,
            group: Some(group.to_owned()),
        };
        let start = Start {
            automatic: false,
            restart: false,
            as_one_of_several: multi_instance(&settings.launch),
            switched: true,
        };
        self.note(from, HistoryKind::Rotated { to: next });
        self.queue_start(clients, next, goal, start);
        self.report("account_switched", next, reason);
        Ok(next)
    }

    pub(super) async fn one_switch(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.scheduled.switching.lock().await
    }

    /// Whether this process is the one that switches accounts by itself.
    pub(super) fn acts_by_itself(&self) -> bool {
        self.scheduled.timed.load(Ordering::SeqCst)
    }

    /// The group whose enabled switch counts `account`'s turn.
    pub(super) fn turn_of(&self, account: AccountId) -> Option<String> {
        let runs = lock(&self.scheduled.runs);
        let mut runs = runs.iter();
        runs.find(|(_, run)| run.active == Some(account))
            .map(|(group, _)| group.clone())
    }

    /// The account was switched to in its group, and its turn starts.
    pub(super) async fn took_turn(&self, group: &str, next: AccountId, awake: Duration) {
        if let Some(run) = lock(&self.scheduled.runs).get_mut(group) {
            *run = Run {
                active: Some(next),
                target: Some(next),
                seen: awake,
                ..Run::default()
            };
        }
        self.keep_turn(group, Some(next), Duration::ZERO);
        self.write_progress().await;
    }

    /// The user's "Switch now". Quiet hours do not stop what the user asks for.
    pub async fn switch_now(self: &Arc<Self>, group: &str) -> Result<AccountId, EngineError> {
        let clients = self.clients()?;
        let _one = self.scheduled.switching.lock().await;
        let all = self.store.read(|data| members(data, Some(group)))?;
        let active = lock(&self.scheduled.runs)
            .get(group)
            .and_then(|run| run.active);
        let from = {
            let watch = lock(&clients.watch);
            let running = |id: &AccountId| !watch.replaceable(*id).is_empty();
            let newest = |id: &AccountId| watch.replaceable(*id).iter().map(|k| k.started).max();
            // One that was protected during its turn is not switched away from.
            let active = active.filter(|id| all.iter().any(|m| m.id == *id));
            active.filter(running).or_else(|| {
                let ids = all.iter().filter(|m| m.here).map(|m| m.id).filter(running);
                ids.max_by_key(newest)
            })
        };
        let from = from.ok_or_else(|| refused("No account of this group is running."))?;
        let kicked = kicked(clients).iter().any(|(id, _)| *id == from);
        let flagged = all.iter().any(|m| {
            m.id == from && m.state != StateKind::Done && stops_schedule(m.state).is_some()
        });
        if kicked || flagged {
            return Err(refused(
                "Roblox stopped this account, so Suigin does not switch away from it.",
            ));
        }
        let next = self
            .switch(clients, group, from, "switch_now", false)
            .await
            .map_err(|held| refused(held.why()))?;
        let awake = lock(&clients.watch).awake();
        self.took_turn(group, next, awake).await;
        Ok(next)
    }

    /// Removes finished accounts after making a backup. Those no longer marked
    /// as done are left. Nothing is removed when the backup fails.
    /// Returns the accounts it removed.
    pub async fn remove_finished(&self, ids: &[AccountId]) -> Result<Vec<AccountId>, EngineError> {
        if self.done_of(ids)?.is_empty() {
            return Ok(Vec::new());
        }
        self.store.back_up().await?;
        // Read again: a mark may have been cleared while the backup was made.
        let done = self.done_of(ids)?;
        self.remove_accounts(&done).await?;
        Ok(done)
    }

    fn done_of(&self, ids: &[AccountId]) -> Result<Vec<AccountId>, EngineError> {
        self.store.read(|data| {
            let done = data.accounts.iter().map(|r| &r.account);
            let done = done.filter(|a| a.state.kind == StateKind::Done && !a.protected);
            done.map(|a| a.id).filter(|id| ids.contains(id)).collect()
        })
    }

    // ------------------------------------------------------------- webhooks

    pub fn has_completion_webhook(&self) -> Result<bool, EngineError> {
        self.store
            .read(|data| data.secrets.completion_webhook.is_some())
    }

    pub async fn set_completion_webhook(
        &self,
        url: Option<SecretString>,
    ) -> Result<(), EngineError> {
        if url
            .as_ref()
            .is_some_and(|u| !u.expose().starts_with("https://"))
        {
            return Err(refused("The address must start with https://."));
        }
        self.scheduled.hook_failed.store(false, Ordering::SeqCst);
        self.change(|data| data.secrets.completion_webhook = url)
            .await
    }

    /// Tells the completion webhook, if one is saved. Returns at once.
    pub(crate) fn report(
        self: &Arc<Self>,
        event: &'static str,
        account: AccountId,
        reason: &'static str,
    ) {
        let Some(notifier) = self.scheduled.notifier.get().cloned() else {
            return;
        };
        let timestamp = self.clock.wall().to_offset(UtcOffset::UTC);
        let wanted = self.store.read(|data| {
            let url = data.secrets.completion_webhook.clone()?;
            let account = &store::find(data, account)?.account;
            let hidden = data.settings.general.hide_usernames;
            let report = CompletionReport {
                event,
                account_id: account.id,
                user_id: account.user_id,
                username: (!hidden).then(|| account.username.clone()),
                reason,
                timestamp,
            };
            Some((url, serde_json::to_string(&report).ok()?))
        });
        let Ok(Some((url, body))) = wanted else {
            return;
        };
        let engine = Arc::downgrade(self);
        tokio::spawn(async move {
            let sent = notifier.completion(&url, &body).await;
            let Some(engine) = engine.upgrade() else {
                return;
            };
            if !engine.scheduled.hook_failed.swap(!sent, Ordering::SeqCst) && !sent {
                engine.emit(Event::Notice {
                    severity: Severity::Warning,
                    message: "The completion webhook could not be reached.".to_owned(),
                    next_step: Some("Check the address in the notification settings.".to_owned()),
                });
            }
        });
    }

    /// Sends a test message to the saved Discord webhook, which stays in here.
    /// `false` when it could not be sent.
    pub async fn test_discord_webhook(&self) -> Result<bool, EngineError> {
        let url = self
            .store
            .read(|data| data.secrets.discord_webhook.clone())?;
        let (Some(url), Some(notifier)) = (url, self.scheduled.notifier.get()) else {
            return Ok(false);
        };
        Ok(notifier.webhook(&url, "This is a test notification.").await)
    }

    pub async fn test_completion_webhook(&self) -> Result<bool, EngineError> {
        let url = self
            .store
            .read(|data| data.secrets.completion_webhook.clone())?;
        let (Some(url), Some(notifier)) = (url, self.scheduled.notifier.get()) else {
            return Ok(false);
        };
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        let format = time::format_description::well_known::Rfc3339;
        let at = now.format(&format).unwrap_or_default();
        let body = format!("{{\"event\":\"test\",\"timestamp\":\"{at}\"}}");
        Ok(notifier.completion(&url, &body).await)
    }

    /// Says so when an account must wait out the least time between launches.
    pub(super) fn say_if_held(&self, clients: &Clients, account: AccountId) {
        let Some(wait) = clients.queue.held_for(account) else {
            return;
        };
        let minutes = wait.as_secs().div_ceil(60);
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        self.emit(Event::Notice {
            severity: Severity::Info,
            message: format!(
                "{} was launched a short while ago. It starts again in about {minutes} {unit}.",
                self.public_name(account)
            ),
            next_step: Some(
                "The least time between two launches is in the launching settings.".to_owned(),
            ),
        });
    }

    pub(super) async fn schedule_launch_failed(&self, account: AccountId, error: &LaunchError) {
        // These were refused before anything was tried.
        let tried = !matches!(
            error,
            LaunchError::Cancelled
                | LaunchError::NeedsMultiInstance
                | LaunchError::AccountExpired
                | LaunchError::AccountModerated
        );
        if tried {
            self.stop_schedules_of(account, "it could not be launched")
                .await;
        }
    }
}

/// Accounts whose open client says Roblox put it out of the game.
pub(super) fn kicked(clients: &Clients) -> Vec<(AccountId, &'static str)> {
    let snapshots = lock(&clients.watch).snapshots().into_iter();
    snapshots
        .filter_map(|s| match s.connection {
            ConnectionState::Disconnected {
                code: Some(code), ..
            } => Some((s.account?, disconnect_stops_schedule(code)?)),
            _ => None,
        })
        .collect()
}

fn group_name(group: &str) -> String {
    if group.is_empty() {
        "the accounts without a group".to_owned()
    } else {
        format!("group {group}")
    }
}
