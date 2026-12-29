//! Arranging the windows of one group: when asked, and once after a group
//! launch for the groups that have that on.

use std::collections::{HashMap, HashSet};

use ram_core::AccountId;
use ram_core::instance::ProcessKey;
use ram_watch::layout::Spread;

use super::{Clients, lock};
use crate::{Engine, EngineError};

/// The accounts of a group launch whose windows are still to be arranged.
pub(super) type Pending = HashMap<String, HashSet<AccountId>>;

impl Engine {
    /// Tiles the windows of the clients that were launched from `group`, and
    /// of no other client.
    pub async fn arrange_group_windows(
        &self,
        group: &str,
        spread: Spread,
    ) -> Result<(), EngineError> {
        let playing: HashSet<AccountId> = self
            .accounts()?
            .iter()
            .filter(|a| a.playing_in.as_deref() == Some(group) && a.is_in(group))
            .map(|a| a.id)
            .collect();
        let mut running = self.instances()?;
        running.retain(|c| c.account.is_some_and(|id| playing.contains(&id)));
        self.tile(spread, running).await
    }

    /// Only a launch the user asked for is noted, so that nothing is moved
    /// again by a rejoin or a switch.
    pub(super) fn arrange_later(&self, clients: &Clients, group: &str, accounts: Vec<AccountId>) {
        let on = self.store.read(|data| {
            let config = data.grouping.config(group);
            config.is_some_and(|c| c.arrange_after_launch && c.fit.is_none())
        });
        if on.unwrap_or(false) {
            let mut pending = lock(&clients.arranging);
            pending
                .entry(group.to_owned())
                .or_default()
                .extend(accounts);
        }
    }

    /// Arranges a group once none of its launched accounts is still waiting for
    /// a client or a window.
    pub(super) async fn arrange_launched(
        &self,
        clients: &Clients,
        settled: &[(ProcessKey, AccountId)],
    ) -> Result<(), EngineError> {
        let pending = lock(&clients.arranging).clone();
        for (group, accounts) in pending {
            let up = |id: &AccountId| settled.iter().any(|(_, have)| have == id);
            let waited = accounts.iter().any(|&id| {
                clients.queue.knows(id) || !up(&id) && lock(&clients.watch).keeps_place(id)
            });
            if waited {
                continue;
            }
            lock(&clients.arranging).remove(&group);
            // The setting may have changed, and every launch may have failed.
            let on = self.store.read(|data| {
                let config = data.grouping.config(&group);
                config.is_some_and(|c| c.arrange_after_launch && c.fit.is_none())
            })?;
            if on
                && accounts.iter().any(up)
                && let Err(error) = self.arrange_group_windows(&group, Spread::All).await
            {
                tracing::warn!(%error, "the windows of a group were not arranged");
            }
        }
        Ok(())
    }
}
