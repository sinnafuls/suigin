//! Removing finished accounts by itself, when the user asked for that. A child
//! of `clients`, which holds the queue and the watcher.
//!
//! In this order: the turn passes on, the clients are closed, nothing is left
//! waiting to launch, a backup is made and read back, the accounts go.

use std::collections::HashSet;
use std::sync::Arc;

use ram_core::{AccountId, Event, Explain, Severity, StateKind};

use super::schedules::Held;
use super::{Clients, lock};
use crate::Engine;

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
        let Ok(done) = self.store.read(|data| {
            let all = data.accounts.iter().map(|r| &r.account);
            all.filter(|a| a.state.kind == StateKind::Done)
                .map(|a| a.id)
                .collect::<Vec<_>>()
        }) else {
            return;
        };
        let mut ready = Vec::new();
        for account in done {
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
        match self.remove_finished(&ready).await {
            Ok(removed) if !removed.is_empty() => {
                let count = removed.len();
                let accounts = if count == 1 { "account" } else { "accounts" };
                lock(&clients.finished).removed.extend(removed);
                self.emit(Event::Notice {
                    severity: Severity::Info,
                    message: format!("{count} finished {accounts} removed after a backup."),
                    next_step: None,
                });
                // Sent again: the accounts are listed as removed only now.
                self.emit(Event::DataChanged);
            }
            Ok(_) => {}
            Err(error) => {
                lock(&clients.finished).kept.extend(ready);
                self.emit(Event::Notice {
                    severity: Severity::Error,
                    message: format!(
                        "Finished accounts were not removed. {}",
                        error.explain().message
                    ),
                    next_step: Some(
                        "They are kept. Fix the problem, then turn automatic removal off and on."
                            .to_owned(),
                    ),
                });
            }
        }
    }
}
