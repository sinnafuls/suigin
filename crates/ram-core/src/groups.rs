//! Named server pools, how the accounts of a group or session are spread over
//! them, and what happens when one of them is finished. Nothing here does I/O.
//!
//! A private server link in a pool is a secret: it lives in a
//! [`JoinTarget::PrivateServer`], whose codes `Debug` hides.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::account::Account;
use crate::instance::RelaunchPolicy;
use crate::settings::Session;
use crate::{AccountId, JoinTarget, PlaceId};

pub const MAX_POOLS: usize = 50;
pub const MAX_POOL_SERVERS: usize = 200;
pub const MAX_NAME_CHARS: usize = 50;
/// Longer than any share link.
pub const MAX_LINK_CHARS: usize = 2048;

/// How accounts are spread over the servers of a pool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinMode {
    /// The pool is not used.
    #[default]
    None,
    /// Each account in turn gets the next server.
    RoundRobin,
    /// Each account has the server chosen for it.
    Assigned,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolServer {
    pub id: Uuid,
    pub name: String,
    /// A place or a private server.
    pub target: JoinTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerPool {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub servers: Vec<PoolServer>,
}

fn good_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= MAX_NAME_CHARS
}

impl ServerPool {
    /// Why the pool cannot be saved. Never quotes a link.
    pub fn check(&self) -> Result<(), &'static str> {
        if !good_name(&self.name) {
            return Err("A pool needs a name of at most 50 characters.");
        }
        if self.servers.len() > MAX_POOL_SERVERS {
            return Err("A pool holds at most 200 servers.");
        }
        let mut seen = HashSet::new();
        for server in &self.servers {
            if !seen.insert(server.id) {
                return Err("Two servers of the pool have the same ID.");
            }
            if !good_name(&server.name) {
                return Err("A server needs a name of at most 50 characters.");
            }
            match &server.target {
                JoinTarget::Place { place } if place.0 > 0 => {}
                JoinTarget::PrivateServer {
                    place, link_code, ..
                } if place.0 > 0
                    && !link_code.0.is_empty()
                    && link_code.0.len() <= MAX_LINK_CHARS => {}
                _ => return Err("A server is a place or a private server link."),
            }
        }
        Ok(())
    }
}

/// What happens when an account of the group is marked as done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupRotation {
    pub enabled: bool,
    /// Where the finished account is moved. `None` keeps it in its group.
    pub done_group: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupConfig {
    /// The group string, as accounts carry it.
    pub group: String,
    /// For accounts that have no saved game.
    pub default_place: Option<PlaceId>,
    pub mode: JoinMode,
    pub pool: Option<Uuid>,
    /// The server of each account in [`JoinMode::Assigned`].
    pub assigned: BTreeMap<AccountId, Uuid>,
    pub rotation: GroupRotation,
    /// Rejoin rules for the group's accounts that follow the group. Off by default.
    pub relaunch: RelaunchPolicy,
}

/// Everything about pools and groups that is kept in the vault.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grouping {
    pub pools: Vec<ServerPool>,
    pub configs: Vec<GroupConfig>,
}

/// The pool server an account is sent to, or `None` for its ordinary target:
/// with [`JoinMode::None`], without a pool, with an empty one, or when the
/// chosen server is gone. `turn` is the account's place in the launch order.
pub fn pool_target(
    pool: Option<&ServerPool>,
    mode: JoinMode,
    turn: usize,
    assigned: Option<Uuid>,
) -> Option<JoinTarget> {
    let servers = &pool?.servers;
    let server = match mode {
        JoinMode::None => None,
        JoinMode::RoundRobin => servers.get(turn.checked_rem(servers.len())?),
        JoinMode::Assigned => servers.iter().find(|s| Some(s.id) == assigned),
    };
    server.map(|server| server.target.clone())
}

impl Grouping {
    pub fn pool(&self, id: Option<Uuid>) -> Option<&ServerPool> {
        self.pools.iter().find(|p| Some(p.id) == id)
    }

    pub fn config(&self, group: &str) -> Option<&GroupConfig> {
        self.configs.iter().find(|c| c.group == group)
    }

    /// The group's settings, or the ones it has before any are saved.
    pub fn config_or_default(&self, group: &str) -> GroupConfig {
        let found = self.config(group).cloned();
        found.unwrap_or_else(|| GroupConfig {
            group: group.to_owned(),
            ..GroupConfig::default()
        })
    }

    /// Where a group launch sends `account`: its server of the group's pool,
    /// else its saved game, else the group's default place.
    pub fn group_target(
        &self,
        group: &str,
        account: AccountId,
        turn: usize,
        saved: Option<&JoinTarget>,
    ) -> Option<JoinTarget> {
        let config = self.config(group);
        let pooled = config.and_then(|c| {
            let assigned = c.assigned.get(&account).copied();
            pool_target(self.pool(c.pool), c.mode, turn, assigned)
        });
        pooled.or_else(|| saved.cloned()).or_else(|| {
            let place = config?.default_place?;
            Some(JoinTarget::Place { place })
        })
    }

    /// Where the entry at `at` of a session goes.
    pub fn session_target(&self, session: &Session, at: usize) -> Option<JoinTarget> {
        let entry = session.entries.get(at)?;
        let pool = self.pool(session.pool);
        let pooled = pool_target(pool, session.mode, at, entry.server);
        Some(pooled.unwrap_or_else(|| entry.target.clone()))
    }

    /// The relaunch rules that apply to `account`: the group's when the account
    /// follows its group and the group's rules are on; otherwise its own.
    pub fn relaunch_for(&self, account: &Account) -> RelaunchPolicy {
        if account.follow_group_relaunch
            && let Some(config) = self.config(&account.group)
            && config.relaunch.enabled
        {
            return config.relaunch.clone();
        }
        account.relaunch.clone()
    }

    /// Nothing runs until the user turns it on again.
    pub fn switch_off(&mut self) {
        for config in &mut self.configs {
            config.rotation.enabled = false;
            config.relaunch.enabled = false;
        }
    }

    /// Drops the assigned servers of removed accounts.
    pub fn forget(&mut self, accounts: &[AccountId]) {
        for config in &mut self.configs {
            config.assigned.retain(|id, _| !accounts.contains(id));
        }
    }

    /// Drops choices of pools and servers that no longer exist.
    pub fn prune(&mut self, sessions: &mut [Session]) {
        let pools: HashSet<Uuid> = self.pools.iter().map(|p| p.id).collect();
        let servers: HashSet<Uuid> = self
            .pools
            .iter()
            .flat_map(|p| p.servers.iter().map(|s| s.id))
            .collect();
        for config in &mut self.configs {
            config.pool = config.pool.filter(|id| pools.contains(id));
            config.assigned.retain(|_, id| servers.contains(id));
        }
        for session in sessions {
            session.pool = session.pool.filter(|id| pools.contains(id));
            for entry in &mut session.entries {
                entry.server = entry.server.filter(|id| servers.contains(id));
            }
        }
    }
}

#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
