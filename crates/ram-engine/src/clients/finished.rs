//! Removing finished accounts by itself, when the user asked for that. A child
//! of `clients`, which holds the queue and the watcher.
//!
//! In this order: the turn passes on, the clients are closed, nothing is left
//! waiting to launch, a backup is made and read back, the accounts go.

use std::collections::HashSet;
use std::sync::Arc;

use ram_core::{AccountId, Event, Explain, Severity, StateKind};

use super::schedules::{Held, kicked};
use super::{Clients, lock};
use crate::{Engine, EngineError};

#[derive(Default)]
pub(super) struct State {
    /// Accounts that stay, because closing or the backup failed. Trying again
    /// at every scan would push the older backups out. Forgotten when the
    /// option is turned off.
    kept: HashSet<AccountId>,
    /// Removed, and whoever holds their browser profiles was not told yet.
    removed: Vec<AccountId>,
}

impl Engine {
    /// Which of `ids` are no longer in the account file. A removal whose save
    /// failed has still happened, so whoever keeps something for an account
    /// asks this rather than trusting the result.
    pub fn gone(&self, ids: &[AccountId]) -> Vec<AccountId> {
        let Ok(left) = self.accounts() else {
            return Vec::new();
        };
        let gone = ids.iter().filter(|id| !left.iter().any(|a| a.id == **id));
        gone.copied().collect()
    }

    /// Accounts removed by itself since the last call, so that what is kept
    /// for them outside the account file can go too.
    pub fn take_removed_finished(&self) -> Vec<AccountId> {
        self.clients
            .as_ref()
            .map(|c| std::mem::take(&mut lock(&c.finished).removed))
            .unwrap_or_default()
    }

    pub(super) async fn remove_done(self: &Arc<Self>, clients: &Clients) {
        if !self.acts_by_itself() {
            return;
        }
        let Ok(on) = self.settings().map(|s| s.general.remove_finished) else {
            return;
        };
        if !on {
            lock(&clients.finished).kept.clear();
            return;
        }
        // Not beside a switch the user asked for.
        let _one = self.one_switch().await;
        // What the user should look at first is not deleted: a kick or ban on
        // screen, or a group whose timed switch Suigin stopped.
        let kicked = kicked(clients);
        let Ok(done) = self.store.read(|data| {
            let stopped = |group: &str| {
                let switch = data.schedules.switch(group);
                switch.is_some_and(|s| s.stopped.is_some())
            };
            let all = data.accounts.iter().map(|r| &r.account);
            all.filter(|a| a.state.kind == StateKind::Done && !a.protected)
                .filter(|a| !a.groups().any(stopped))
                .map(|a| a.id)
                .filter(|id| !kicked.iter().any(|(out, _)| out == id))
                .collect::<Vec<_>>()
        }) else {
            return;
        };
        let mut ready = Vec::new();
        for account in done {
            // Rotation closes and replaces it first.
            if lock(&clients.rotation).waits(account) {
                continue;
            }
            if lock(&clients.finished).kept.contains(&account) || clients.queue.knows(account) {
                continue;
            }
            let playing = !lock(&clients.watch).replaceable(account).is_empty();
            if playing && let Some(group) = self.turn_of(account) {
                match self.switch(clients, &group, account, "done", true).await {
                    Ok(next) => {
                        let awake = lock(&clients.watch).awake();
                        self.took_turn(&group, next, awake).await;
                        continue;
                    }
                    // The next account cannot start yet: this one keeps the
                    // turn, or no switch would ever follow it.
                    Err(Held::Wait(_)) => continue,
                    Err(Held::Nobody(_)) => {}
                }
            }
            let open = lock(&clients.watch).replaceable(account);
            for process in &open {
                if let Err(error) = self.close_client(*process).await {
                    lock(&clients.finished).kept.insert(account);
                    self.warn(Severity::Warning, &error);
                }
            }
            // A client that was just closed is seen gone at a later scan.
            if open.is_empty() {
                ready.push(account);
            }
        }
        if ready.is_empty() {
            return;
        }
        let result = self.remove_finished(&ready).await;
        // Also after an error: the save can fail with the accounts already out.
        let gone = self.gone(&ready);
        let count = gone.len();
        let accounts = if count == 1 { "account" } else { "accounts" };
        lock(&clients.finished).removed.extend(&gone);
        match result {
            Ok(_) if count > 0 => self.emit(Event::Notice {
                severity: Severity::Info,
                message: format!("{count} finished {accounts} removed after a backup."),
                next_step: None,
            }),
            Ok(_) => {}
            Err(error) => {
                let why = error.explain();
                let left = ready.into_iter().filter(|id| !gone.contains(id));
                lock(&clients.finished).kept.extend(left);
                let (message, next_step) = if count == 0 {
                    (
                        format!("Finished accounts were not removed. {}", why.message),
                        "They are kept. Fix the problem, then turn automatic removal off and on."
                            .to_owned(),
                    )
                } else {
                    (
                        format!(
                            "{count} finished {accounts} removed after a backup, but the change \
                             is not saved yet. {}",
                            why.message
                        ),
                        why.next_step,
                    )
                };
                self.emit(Event::Notice {
                    severity: Severity::Error,
                    message,
                    next_step: Some(next_step),
                });
            }
        }
        if count > 0 {
            // Sent again: the accounts are listed as removed only now.
            self.emit(Event::DataChanged);
        }
    }
}

impl Engine {
    /// Removes accounts after a backup that holds them was made and read back.
    /// Returns how many went.
    pub async fn remove_after_backup(&self, ids: &[AccountId]) -> Result<usize, EngineError> {
        if ids.is_empty() {
            return Ok(0);
        }
        self.store.back_up().await?;
        let result = self.remove_accounts(ids).await;
        let gone = self.gone(ids);
        let count = gone.len();
        // Whoever keeps browser profiles learns of it as of a finished account.
        if let Some(clients) = &self.clients {
            lock(&clients.finished).removed.extend(gone);
            self.emit(Event::DataChanged);
        }
        result.map(|()| count)
    }
}
