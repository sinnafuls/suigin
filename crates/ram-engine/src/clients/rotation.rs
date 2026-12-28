//! Launching a whole group, and replacing finished accounts. A child of
//! `clients`, which holds the queue and the watcher.
//!
//! An account that is marked as done in a group, or in a started session, with
//! rotation on has its client closed and another account started in its place.
//! Only the done mark does this: an account Roblox kicked, signed out or
//! restricted is left where it is.

use std::collections::HashSet;
use std::sync::Arc;

use ram_core::groups::{JoinMode, pool_target};
use ram_core::instance::WindowRect;
use ram_core::schedule::may_switch_to;
use ram_core::traits::VaultData;
use ram_core::{AccountId, Event, JoinTarget, Severity, StateKind};
use uuid::Uuid;

use super::schedules::kicked;
use super::{Clients, Goal, Start, blocking, lock, multi_instance};
use crate::{Engine, EngineError, store};

#[derive(Default)]
pub(super) struct State {
    /// Finished accounts that were not dealt with yet.
    pending: Vec<Pending>,
    /// Sessions started since the app started, the latest last.
    active: Vec<Uuid>,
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

/// What rotates a finished account.
enum Scope {
    Session(Uuid),
    Group,
}

enum Step {
    Finished,
    /// Waits for the group's timed switch.
    Yield,
    /// Look again at the next scan, and say why once.
    Wait(Option<&'static str>),
}

fn scope(data: &VaultData, account: AccountId, active: &[Uuid]) -> Option<Scope> {
    let session = active.iter().rev().find_map(|id| {
        let session = data.sessions.iter().find(|s| s.id == *id)?;
        let has = session.entries.iter().any(|e| e.account == account);
        (session.rotation.enabled && has).then_some(Scope::Session(session.id))
    });
    session.or_else(|| {
        let group = &store::find(data, account)?.account.group;
        let config = data.grouping.config(group)?;
        config.rotation.enabled.then_some(Scope::Group)
    })
}

impl Engine {
    /// Starts every account of a group that can be started and is not running.
    /// Returns how many were queued.
    pub fn launch_group(self: &Arc<Self>, group: &str) -> Result<usize, EngineError> {
        self.clients()?;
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
            let able = data.accounts.iter().filter(|r| {
                r.account.group == group
                    && r.cookie.is_some()
                    && may_switch_to(r.account.state.kind)
            });
            // A running account keeps its turn, so that the others do not
            // move onto its server.
            let turns = able.enumerate();
            for (turn, record) in turns.filter(|(_, r)| !busy.contains(&r.account.id)) {
                let account = &record.account;
                let saved = account.saved_target.as_ref();
                match data.grouping.group_target(group, account.id, turn, saved) {
                    Some(target) => jobs.push((
                        account.id,
                        Goal {
                            target,
                            window: None,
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
            self.emit(Event::Notice {
                severity: Severity::Info,
                message: "No account of the group can be started now.".to_owned(),
                next_step: Some(
                    "Finished, signed-out, restricted and running accounts are left out."
                        .to_owned(),
                ),
            });
        }
        if jobs.is_empty() {
            return Ok(0);
        }
        self.launch_goals(jobs)
    }

    pub(super) fn session_started(&self, session: Uuid) {
        if let Some(clients) = &self.clients {
            let mut state = lock(&clients.rotation);
            state.active.retain(|id| *id != session);
            state.active.push(session);
        }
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
        if done && self.acts_by_itself() && scope(data, account, &state.active).is_some() {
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
        let active = lock(&clients.rotation).active.clone();
        let Ok(settings) = self.settings() else {
            return Step::Wait(None);
        };
        let Ok(found) = self.store.read(|data| {
            let record = store::find(data, account)?;
            if record.account.state.kind != StateKind::Done {
                return None;
            }
            let group = record.account.group.clone();
            let switched = data.schedules.switch(&group).is_some_and(|s| s.enabled);
            Some((scope(data, account, &active)?, group, switched))
        }) else {
            return Step::Wait(None);
        };
        let Some((scope, group, switched)) = found else {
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
        let next = self.replacement(clients, account, &group, &scope, was);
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
        let session = match scope {
            Scope::Session(id) => Some((id, next)),
            Scope::Group => None,
        };
        self.put_away(account, &group, session).await;
        lock(&clients.watch).forget_failures(next);
        let start = Start {
            automatic: false,
            restart: false,
            as_one_of_several: multi,
            switched: true,
        };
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

    /// The next account that can take the place of `from`, where the group or
    /// session would send it, and whether that is a server assigned to it.
    fn replacement(
        &self,
        clients: &Clients,
        from: AccountId,
        group: &str,
        scope: &Scope,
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
            let session = match scope {
                Scope::Session(id) => data.sessions.iter().find(|s| s.id == *id),
                Scope::Group => None,
            };
            let source = session.and_then(|s| s.rotation.source_group.as_deref());
            let source = source.unwrap_or(group);
            let all: Vec<_> = data.accounts.iter().collect();
            let at = all.iter().position(|r| r.account.id == from);
            let after = at.map_or(0, |at| at + 1);
            let order = all.iter().cycle().skip(after).take(all.len());
            let able = order.filter(|r| {
                let account = &r.account;
                account.id != from
                    && account.group == source
                    && r.cookie.is_some()
                    && may_switch_to(account.state.kind)
                    && session.is_none_or(|s| s.entries.iter().all(|e| e.account != account.id))
            });
            able.filter_map(|r| {
                let id = r.account.id;
                let saved = r.account.saved_target.as_ref();
                let (assigned, target) = match session {
                    Some(session) => {
                        let at = session.entries.iter().position(|e| e.account == from)?;
                        (false, data.grouping.session_target(session, at))
                    }
                    None => {
                        let own = data
                            .grouping
                            .config(group)
                            .filter(|c| c.mode == JoinMode::Assigned);
                        let own = own.and_then(|c| {
                            let server = c.assigned.get(&id).copied();
                            pool_target(data.grouping.pool(c.pool), c.mode, 0, server)
                        });
                        match own {
                            Some(target) => (true, Some(target)),
                            None => (false, data.grouping.group_target(group, id, 0, saved)),
                        }
                    }
                };
                Some((id, assigned, target))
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
                };
                idle.then_some((id, (goal, assigned)))
            })
    }

    /// Saves who took over the session entry, and moves the finished account to
    /// its group's done group.
    async fn put_away(&self, account: AccountId, group: &str, session: Option<(Uuid, AccountId)>) {
        let moves = self.store.read(|data| {
            let config = data.grouping.config(group)?;
            config
                .rotation
                .done_group
                .clone()
                .filter(|_| config.rotation.enabled)
        });
        let moves = moves.ok().flatten();
        if moves.is_none() && session.is_none() {
            return;
        }
        let saved = self
            .change(|data| {
                if let Some((id, next)) = session
                    && let Some(session) = data.sessions.iter_mut().find(|s| s.id == id)
                    && let Some(entry) = session.entries.iter_mut().find(|e| e.account == account)
                {
                    entry.account = next;
                }
                if let Some(moves) = moves
                    && let Some(record) = store::find_mut(data, account)
                {
                    record.account.group = moves;
                }
            })
            .await;
        if let Err(error) = saved {
            self.warn(Severity::Error, &error);
        }
    }
}
