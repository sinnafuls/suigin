//! Launching a whole group, and replacing finished accounts. A child of
//! `clients`, which holds the queue and the watcher.
//!
//! An account that is marked as done in a group with
//! rotation on has its client closed and another account started in its place.
//! Only the done mark does this: an account Roblox kicked, signed out or
//! restricted is left where it is.

use std::collections::HashSet;
use std::sync::Arc;

use ram_core::groups::{JoinMode, pool_target};
use ram_core::history::HistoryKind;
use ram_core::instance::WindowRect;
use ram_core::schedule::may_switch_to;
use ram_core::traits::VaultData;
use ram_core::{Account, AccountId, Event, JoinTarget, Severity, StateKind};

use super::schedules::kicked;
use super::{Clients, Goal, Start, blocking, lock, multi_instance};
use crate::{Engine, EngineError, store};

#[derive(Default)]
pub(super) struct State {
    /// Finished accounts that were not dealt with yet.
    pending: Vec<Pending>,
}

#[derive(Clone, Copy)]
struct Pending {
    account: AccountId,
    /// It had a client, or was about to get one, when it was marked. A script
    /// may end its game before the next scan.
    was_playing: bool,
    /// Why it waits was said.
    noticed: bool,
    /// The group's timed switch passes its turn on.
    yields: bool,
}

impl State {
    pub(super) fn waits(&self, account: AccountId) -> bool {
        self.pending
            .iter()
            .any(|p| p.account == account && !p.yields)
    }
}

enum Step {
    Finished,
    /// Waits for the group's timed switch.
    Yield,
    /// Look again at the next scan, and say why once.
    Wait(Option<&'static str>),
}

/// The group that replaces the account when it is finished.
fn scope(data: &VaultData, account: AccountId) -> Option<String> {
    let found = &store::find(data, account)?.account;
    if found.protected {
        return None;
    }
    let mut groups = found.rule_groups();
    let rotates = |g: &&str| data.grouping.config(g).is_some_and(|c| c.rotation.enabled);
    groups.find(rotates).map(str::to_owned)
}

impl Engine {
    /// Starts every account of a group that can be started and is not running.
    /// Returns how many were queued.
    pub fn launch_group(self: &Arc<Self>, group: &str) -> Result<usize, EngineError> {
        let clients = self.clients()?;
        // Asked first: the watcher is not looked at while the data is held.
        let busy: HashSet<AccountId> = self
            .accounts()?
            .iter()
            .map(|a| a.id)
            .filter(|&id| self.in_use(id))
            .collect();
        let (jobs, homeless) = self.store.read(|data| {
            let mut jobs = Vec::new();
            let mut homeless = 0;
            let config = data.grouping.config(group);
            let able = data.accounts.iter().filter(|r| {
                r.account.is_in(group) && r.cookie.is_some() && may_switch_to(r.account.state.kind)
            });
            // A running account keeps its turn, so that the others do not
            // move onto its server.
            let turns = able.enumerate();
            // A protected one keeps its turn too.
            let free = turns.filter(|(_, r)| !r.account.protected && !busy.contains(&r.account.id));
            for (turn, record) in free {
                let account = &record.account;
                let saved = account.saved_target.as_ref();
                match data.grouping.group_target(group, account.id, turn, saved) {
                    Some(target) => jobs.push((
                        account.id,
                        Goal {
                            target,
                            window: config.and_then(|c| c.windows.get(&account.id).copied()),
                            group: Some(group.to_owned()),
                        },
                    )),
                    None => homeless += 1,
                }
            }
            (jobs, homeless)
        })?;
        if homeless > 0 {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: format!("{homeless} of the group have nowhere to go and were left out."),
                next_step: Some("Set a default place for the group.".to_owned()),
            });
        } else if jobs.is_empty() {
            let waits = |a: &Account| a.is_in(group) && clients.queue.knows(a.id);
            let (message, next_step) = if self.accounts()?.iter().any(waits) {
                (
                    "The group is already waiting to launch.",
                    "Its accounts start one after another.",
                )
            } else {
                (
                    "No account of the group can be started now.",
                    "Finished, signed-out, restricted, protected and running accounts are left out.",
                )
            };
            self.emit(Event::Notice {
                severity: Severity::Info,
                message: message.to_owned(),
                next_step: Some(next_step.to_owned()),
            });
        }
        if jobs.is_empty() {
            return Ok(0);
        }
        let accounts = jobs.iter().map(|(id, _)| *id).collect();
        self.aim_group(clients, group, &jobs);
        let queued = self.launch_goals(jobs)?;
        self.arrange_later(clients, group, accounts);
        Ok(queued)
    }

    /// Called for each done mark that changes, while the data is being changed.
    pub(crate) fn note_done(
        &self,
        data: &VaultData,
        account: AccountId,
        done: bool,
        was_playing: bool,
    ) {
        let Some(clients) = &self.clients else {
            return;
        };
        let mut state = lock(&clients.rotation);
        state.pending.retain(|p| p.account != account);
        if done && self.acts_by_itself() && scope(data, account).is_some() {
            state.pending.push(Pending {
                account,
                was_playing,
                noticed: false,
                yields: false,
            });
        }
    }

    pub(super) async fn rotate(self: &Arc<Self>, clients: &Clients) {
        if !self.acts_by_itself() {
            return;
        }
        let waiting = lock(&clients.rotation).pending.clone();
        if waiting.is_empty() {
            return;
        }
        // Not beside a switch the user asked for.
        let _one = self.one_switch().await;
        for pending in waiting {
            let account = pending.account;
            match self.rotate_one(clients, account, pending.was_playing).await {
                Step::Finished => lock(&clients.rotation)
                    .pending
                    .retain(|p| p.account != account),
                Step::Yield => {
                    let mut state = lock(&clients.rotation);
                    if let Some(p) = state.pending.iter_mut().find(|p| p.account == account) {
                        p.yields = true;
                    }
                }
                Step::Wait(why) => {
                    let Some(why) = why.filter(|_| !pending.noticed) else {
                        continue;
                    };
                    let mut state = lock(&clients.rotation);
                    if let Some(p) = state.pending.iter_mut().find(|p| p.account == account) {
                        p.noticed = true;
                    }
                    drop(state);
                    self.say_not_replaced(account, why, "Suigin does it when it can.");
                }
            }
        }
    }

    fn say_not_replaced(&self, account: AccountId, why: &str, next_step: &str) {
        self.emit(Event::Notice {
            severity: Severity::Info,
            message: format!(
                "{} is finished and was not replaced. {why}",
                self.public_name(account)
            ),
            next_step: Some(next_step.to_owned()),
        });
    }

    async fn rotate_one(
        self: &Arc<Self>,
        clients: &Clients,
        account: AccountId,
        was_playing: bool,
    ) -> Step {
        let Ok(settings) = self.settings() else {
            return Step::Wait(None);
        };
        let Ok(found) = self.store.read(|data| {
            let record = store::find(data, account)?;
            if record.account.state.kind != StateKind::Done {
                return None;
            }
            let group = scope(data, account)?;
            let switched = data.schedules.switch(&group).is_some_and(|s| s.enabled);
            Some((group, switched))
        }) else {
            return Step::Wait(None);
        };
        let Some((group, switched)) = found else {
            return Step::Finished;
        };
        // It stays on screen for the user to see.
        if kicked(clients).iter().any(|(id, _)| *id == account) {
            return Step::Finished;
        }
        let processes = lock(&clients.watch).replaceable(account);
        let playing = !processes.is_empty() || clients.queue.knows(account);
        // The timed switch of the group picks who comes next: two would start
        // two accounts.
        if switched {
            if playing {
                return Step::Yield;
            }
            self.put_away(account, &group, None).await;
            return Step::Finished;
        }
        // Without a client there is no place to fill.
        if !playing && !was_playing {
            self.put_away(account, &group, None).await;
            return Step::Finished;
        }
        if clients.queue.is_paused() {
            return Step::Wait(None);
        }
        let multi = multi_instance(&settings.launch);
        if multi {
            if clients.hold(&settings.launch).is_err() {
                return Step::Wait(Some("Multi-instance is not available."));
            }
        } else {
            let stages = clients.queue.stages();
            let queued = stages
                .iter()
                .any(|(id, stage)| *id != account && !stage.is_final());
            if queued || lock(&clients.watch).others_run(account) {
                return Step::Wait(Some("Another account's client is open."));
            }
        }
        // Before closing: where it was, and in which window.
        let goal = lock(&clients.watch).goal_of(account);
        let rect = match processes.first() {
            Some(&process) => self.window_of(clients, process).await,
            None => None,
        };
        clients.queue.cancel(account);
        for process in processes {
            if let Err(error) = self.close_client(process).await {
                self.warn(Severity::Warning, &error);
                self.say_not_replaced(account, "Its client could not be closed.", "Close it.");
                return Step::Finished;
            }
        }
        let was = goal.as_ref().map(|g| g.target.clone());
        let next = self.replacement(clients, account, &group, was);
        let Some((next, mut target_goal)) = next else {
            self.put_away(account, &group, None).await;
            self.say_not_replaced(
                account,
                "No other account can be started now.",
                "Add an account to the group or launch one by hand.",
            );
            return Step::Finished;
        };
        if let Some(goal) = goal {
            // An assigned server of the replacement's own comes first.
            if !target_goal.1 {
                target_goal.0.target = goal.target;
            }
            target_goal.0.window = goal.window;
        }
        let mut goal = target_goal.0;
        goal.window = goal.window.or(rect);
        self.put_away(account, &group, Some(next)).await;
        lock(&clients.watch).forget_failures(next);
        let start = Start {
            automatic: false,
            restart: false,
            as_one_of_several: multi,
            switched: true,
        };
        self.note(account, HistoryKind::Rotated { to: next });
        self.queue_start(clients, next, goal, start);
        Step::Finished
    }

    async fn window_of(
        &self,
        clients: &Clients,
        process: ram_core::instance::ProcessKey,
    ) -> Option<WindowRect> {
        let processes = Arc::clone(&clients.processes);
        let rect = blocking(move || processes.window_rect(process)).await;
        rect.ok()?.ok()
    }

    /// The next account that can take the place of `from`, where the group
    /// would send it, and whether that is a server assigned to it.
    fn replacement(
        &self,
        clients: &Clients,
        from: AccountId,
        group: &str,
        // Where the finished account was, for a replacement with no target of
        // its own.
        was: Option<JoinTarget>,
    ) -> Option<(AccountId, (Goal, bool))> {
        let kicked = kicked(clients);
        let waits: Vec<AccountId> = {
            let state = lock(&clients.rotation);
            state.pending.iter().map(|p| p.account).collect()
        };
        let candidates = self.store.read(|data| {
            let config = data.grouping.config(group);
            let source = config.and_then(|c| c.rotation.source_group.as_deref());
            let source = source.unwrap_or(group);
            let all: Vec<_> = data.accounts.iter().collect();
            let at = all.iter().position(|r| r.account.id == from);
            let after = at.map_or(0, |at| at + 1);
            let order = all.iter().cycle().skip(after).take(all.len());
            let able = order.filter(|r| {
                let account = &r.account;
                account.id != from
                    && !account.protected
                    && account.is_in(source)
                    && r.cookie.is_some()
                    && may_switch_to(account.state.kind)
            });
            able.map(|r| {
                let id = r.account.id;
                let saved = r.account.saved_target.as_ref();
                let own = config.filter(|c| c.mode == JoinMode::Assigned);
                let own = own.and_then(|c| {
                    let server = c.assigned.get(&id).copied();
                    pool_target(data.grouping.pool(c.pool), c.mode, 0, server)
                });
                let (assigned, target) = match own {
                    Some(target) => (true, Some(target)),
                    None => (false, data.grouping.group_target(group, id, 0, saved)),
                };
                (id, assigned, target)
            })
            .collect::<Vec<_>>()
        });
        let watch = lock(&clients.watch);
        let stages = clients.queue.stages();
        candidates
            .ok()?
            .into_iter()
            .find_map(|(id, assigned, target)| {
                let idle = !watch.has_client(id)
                    && stages.get(&id).is_none_or(|s| s.is_final())
                    && !waits.contains(&id)
                    && !kicked.iter().any(|(out, _)| *out == id);
                let goal = Goal {
                    target: target.or_else(|| was.clone())?,
                    window: None,
                    group: Some(group.to_owned()),
                };
                idle.then_some((id, (goal, assigned)))
            })
    }

    /// Moves the finished account to its group's done group, and gives its place
    /// in the group to `next`.
    async fn put_away(&self, account: AccountId, group: &str, next: Option<AccountId>) {
        let rotation = self.store.read(|data| {
            let config = data.grouping.config(group)?;
            Some(config.rotation.clone()).filter(|r| r.enabled)
        });
        let Some(rotation) = rotation.ok().flatten() else {
            return;
        };
        let moves = rotation.done_group;
        // When both stay in the group, each keeps what was chosen for it.
        let next = next.filter(|_| moves.is_some() || rotation.source_group.is_some());
        if moves.is_none() && next.is_none() {
            return;
        }
        let saved = self
            .change(|data| {
                if let Some(next) = next
                    && let Some(record) = store::find_mut(data, next)
                {
                    record.account.join(group);
                    data.grouping.hand_over(group, account, next);
                }
                if let Some(moves) = moves
                    && let Some(record) = store::find_mut(data, account)
                {
                    record.account.move_to(group, &moves);
                }
            })
            .await;
        if let Err(error) = saved {
            self.warn(Severity::Error, &error);
        }
    }
}
