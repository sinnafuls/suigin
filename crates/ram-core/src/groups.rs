//! Named server pools, how the accounts of a group are spread over
//! them, and what happens when one of them is finished. Nothing here does I/O.
//!
//! A private server link in a pool is a secret: it lives in a
//! [`JoinTarget::PrivateServer`], whose codes `Debug` hides.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::account::Account;
use crate::instance::{RelaunchPolicy, WindowRect};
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

pub fn good_name(name: &str) -> bool {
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
    /// The group replacements come from; each one joins this group. `None` is
    /// this group itself.
    pub source_group: Option<String>,
    /// Where the finished account is moved. `None` keeps it in its group.
    pub done_group: Option<String>,
}

/// How a public server is picked for the group's accounts that are not given
/// one by a pool or by their own target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerStrategy {
    #[default]
    Off,
    /// The fullest server with room for all of them.
    BestFit,
    Fullest,
    Emptiest,
    Random,
}

/// Makes the windows of a group square, so that all of them fit on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FitScreen {
    /// The monitor, primary first. `None` shares them out over all monitors.
    pub monitor: Option<usize>,
    /// Windows side by side on each monitor. `None` makes them as large as
    /// fits.
    #[serde(alias = "rows")]
    pub per_row: Option<u32>,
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
    pub server_strategy: ServerStrategy,
    /// Only servers whose looked-up region contains this. Empty is anywhere.
    pub server_region: String,
    /// The server of each account in [`JoinMode::Assigned`].
    pub assigned: BTreeMap<AccountId, Uuid>,
    /// The game of an account in this group, when it is not its saved one.
    pub places: BTreeMap<AccountId, JoinTarget>,
    /// Where the window of an account goes when the group is launched.
    pub windows: BTreeMap<AccountId, WindowRect>,
    /// While set, it wins over `windows` and every other size or position.
    pub fit: Option<FitScreen>,
    /// Arranges the group's windows once after it is launched. `fit` wins.
    pub arrange_after_launch: bool,
    /// Launches the group. For example `Ctrl+Alt+1`.
    pub hotkey: Option<String>,
    pub rotation: GroupRotation,
    /// Rejoin rules for the group's accounts that follow the group. Off by default.
    pub relaunch: RelaunchPolicy,
    /// Gives each client open for this group an even share of the PC's
    /// processors. An account with its own processor limit keeps that.
    pub split_processors: bool,
    /// Frame-rate cap for this group's clients that have none of their own.
    pub fps_cap: Option<u16>,
}

/// Every group there is: those of the accounts, and those with settings that
/// have no account yet.
pub fn all_names<'a>(
    accounts: impl IntoIterator<Item = &'a Account>,
    grouping: &'a Grouping,
) -> BTreeSet<&'a str> {
    let used = accounts.into_iter().flat_map(Account::groups);
    let set_up = grouping.configs.iter().map(|c| c.group.as_str());
    used.chain(set_up).collect()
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
    /// else its game in this group, else its saved game, else the group's
    /// default place.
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
        let own = || config?.places.get(&account).cloned();
        pooled.or_else(own).or_else(|| saved.cloned()).or_else(|| {
            let place = config?.default_place?;
            Some(JoinTarget::Place { place })
        })
    }

    /// The group's settings, added when there are none.
    pub fn config_mut(&mut self, group: &str) -> &mut GroupConfig {
        let at = self.configs.iter().position(|c| c.group == group);
        let at = at.unwrap_or_else(|| {
            self.configs.push(self.config_or_default(group));
            self.configs.len() - 1
        });
        &mut self.configs[at]
    }

    /// Gives what was chosen for `from` in a group to the account that takes
    /// its place there.
    pub fn hand_over(&mut self, group: &str, from: AccountId, to: AccountId) {
        let config = self.config_mut(group);
        if let Some(server) = config.assigned.remove(&from) {
            config.assigned.entry(to).or_insert(server);
        }
        if let Some(target) = config.places.remove(&from) {
            config.places.entry(to).or_insert(target);
        }
        if let Some(rect) = config.windows.remove(&from) {
            config.windows.insert(to, rect);
        }
    }

    pub fn rename(&mut self, old: &str, new: &str) {
        for config in &mut self.configs {
            if config.group == old {
                config.group = new.to_owned();
            }
            let others = [
                &mut config.rotation.source_group,
                &mut config.rotation.done_group,
            ];
            for name in others.into_iter().flatten().filter(|name| *name == old) {
                *name = new.to_owned();
            }
        }
    }

    /// Drops the group's settings, and stops other groups from using it.
    pub fn remove(&mut self, group: &str) {
        self.configs.retain(|c| c.group != group);
        for config in &mut self.configs {
            let rotation = &mut config.rotation;
            // Taking replacements from elsewhere instead was not asked for.
            if rotation.source_group.as_deref() == Some(group) {
                rotation.source_group = None;
                rotation.enabled = false;
            }
            if rotation.done_group.as_deref() == Some(group) {
                rotation.done_group = None;
            }
        }
    }

    /// The relaunch rules that apply to `account`: those of the group it was
    /// launched from, or of the first of its groups that has them on when it
    /// was launched on its own. Otherwise, or when it does not follow its
    /// groups, its own.
    pub fn relaunch_for(&self, account: &Account) -> RelaunchPolicy {
        let mut groups = account.rule_groups().filter_map(|g| self.config(g));
        let rule = groups.find(|c| c.relaunch.enabled);
        let mut policy = match rule.filter(|_| account.follow_group_relaunch) {
            Some(config) => config.relaunch.clone(),
            None => account.relaunch.clone(),
        };
        policy.enabled &= !account.protected;
        policy
    }

    /// Nothing runs until the user turns it on again.
    pub fn switch_off(&mut self) {
        for config in &mut self.configs {
            config.rotation.enabled = false;
            config.relaunch.enabled = false;
        }
    }

    /// Drops what was chosen for removed accounts.
    pub fn forget(&mut self, accounts: &[AccountId]) {
        for config in &mut self.configs {
            config.assigned.retain(|id, _| !accounts.contains(id));
            config.places.retain(|id, _| !accounts.contains(id));
            config.windows.retain(|id, _| !accounts.contains(id));
        }
    }

    /// Drops what was chosen for the account in groups it is not in, so that a
    /// private link does not stay behind.
    pub fn forget_left(&mut self, account: &Account) {
        for config in &mut self.configs {
            if !account.is_in(&config.group) {
                config.assigned.remove(&account.id);
                config.places.remove(&account.id);
                config.windows.remove(&account.id);
            }
        }
    }

    /// Drops choices of pools and servers that no longer exist.
    pub fn prune(&mut self) {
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
    }
}

#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
