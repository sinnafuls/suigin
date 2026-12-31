//! Server pools and what a group does with them. Launching a group and
//! rotation are in `clients/rotation.rs`.

use ram_core::account::{Account, DEFAULT_GROUP};
use ram_core::groups::{GroupConfig, Grouping, MAX_POOLS, ServerPool, all_names, good_name};
use ram_core::traits::VaultData;
use ram_core::{AccountId, ApiError};
use uuid::Uuid;

use crate::{Engine, EngineError, store};

fn refused(why: &'static str) -> EngineError {
    ApiError::InvalidInput(why).into()
}

fn known(data: &VaultData, group: &str) -> Result<(), EngineError> {
    let accounts = data.accounts.iter().map(|r| &r.account);
    let found = all_names(accounts, &data.grouping).contains(group);
    found.then_some(()).ok_or(EngineError::NoSuchGroup)
}

/// Changes one account. A group typed for it is the existing one when only the
/// case differs, and it leaves nothing behind in a group it is taken out of.
pub(crate) fn edit(
    data: &mut VaultData,
    id: AccountId,
    change: impl FnOnce(&mut Account),
) -> Result<(), EngineError> {
    let record = store::find(data, id).ok_or(EngineError::NoSuchAccount)?;
    let mut account = record.account.clone();
    change(&mut account);
    account.id = id;
    if account.group != record.account.group {
        let name = match account.group.trim() {
            "" => DEFAULT_GROUP,
            name => name,
        };
        if !good_name(name) {
            return Err(refused("A group name has at most 50 characters."));
        }
        let accounts = data.accounts.iter().map(|r| &r.account);
        let names = all_names(accounts, &data.grouping);
        let same = |have: &&&str| have.to_lowercase() == name.to_lowercase();
        let found = names.get(name).or_else(|| names.iter().find(same));
        let name = found.map_or(name, |have| have).to_owned();
        account.list_under(name);
    }
    data.grouping.forget_left(&account);
    if let Some(record) = store::find_mut(data, id) {
        record.account = account;
    }
    Ok(())
}

/// `name` trimmed, if no group but `except` has it, however it is written.
fn free_name(data: &VaultData, name: &str, except: Option<&str>) -> Result<String, EngineError> {
    let name = name.trim();
    if !good_name(name) {
        return Err(refused("A group needs a name of at most 50 characters."));
    }
    let accounts = data.accounts.iter().map(|r| &r.account);
    let taken = all_names(accounts, &data.grouping)
        .into_iter()
        .any(|have| Some(have) != except && have.to_lowercase() == name.to_lowercase());
    if taken {
        return Err(refused("There is already a group with that name."));
    }
    Ok(name.to_owned())
}

impl Engine {
    pub fn grouping(&self) -> Result<Grouping, EngineError> {
        self.store.read(|data| data.grouping.clone())
    }

    /// Adds the pool, or replaces the one with the same ID.
    pub async fn save_pool(&self, pool: ServerPool) -> Result<(), EngineError> {
        pool.check().map_err(refused)?;
        self.change(|data| {
            let pools = &mut data.grouping.pools;
            match pools.iter().position(|p| p.id == pool.id) {
                Some(at) => pools[at] = pool,
                None if pools.len() >= MAX_POOLS => {
                    return Err(refused("There can be at most 50 server pools."));
                }
                None => pools.push(pool),
            }
            data.grouping.prune();
            Ok(())
        })
        .await?
    }

    pub async fn remove_pool(&self, id: Uuid) -> Result<(), EngineError> {
        self.change(|data| {
            data.grouping.pools.retain(|p| p.id != id);
            data.grouping.prune();
        })
        .await
    }

    /// Every group there is, sorted.
    pub fn groups(&self) -> Result<Vec<String>, EngineError> {
        self.store.read(|data| {
            let accounts = data.accounts.iter().map(|r| &r.account);
            let names = all_names(accounts, &data.grouping);
            names.into_iter().map(str::to_owned).collect()
        })
    }

    /// An empty group, which stays until it is removed.
    pub async fn create_group(&self, name: &str) -> Result<String, EngineError> {
        self.change(|data| {
            let name = free_name(data, name, None)?;
            data.grouping.config_mut(&name);
            Ok(name)
        })
        .await?
    }

    /// Renames the group everywhere it is used.
    pub async fn rename_group(&self, old: &str, new: &str) -> Result<String, EngineError> {
        let renamed = self.change(|data| {
            known(data, old)?;
            let new = free_name(data, new, Some(old))?;
            for record in &mut data.accounts {
                let account = &mut record.account;
                if account.other_groups.remove(old) {
                    account.other_groups.insert(new.clone());
                }
                for name in std::iter::once(&mut account.group).chain(&mut account.playing_in) {
                    if name == old {
                        name.clone_from(&new);
                    }
                }
            }
            data.grouping.rename(old, &new);
            data.schedules.rename_group(old, &new);
            Ok::<_, EngineError>(new)
        });
        let new = renamed.await??;
        self.group_renamed(old, &new);
        Ok(new)
    }

    /// Removes the group and its settings. Its accounts are kept: one that is
    /// in no other group goes to the default one.
    pub async fn remove_group(&self, group: &str) -> Result<(), EngineError> {
        if group == DEFAULT_GROUP {
            return Err(refused(
                "The default group holds the accounts that are in no other group.",
            ));
        }
        self.change(|data| {
            known(data, group)?;
            for record in &mut data.accounts {
                record.account.leave(group);
            }
            data.grouping.remove(group);
            data.schedules.remove_group(group);
            Ok(())
        })
        .await?
    }

    /// Adds accounts to the group, or takes them out. Their other groups stay.
    pub async fn set_members(
        &self,
        group: &str,
        ids: &[AccountId],
        member: bool,
    ) -> Result<(), EngineError> {
        self.change(|data| {
            known(data, group)?;
            if ids.iter().any(|id| store::find(data, *id).is_none()) {
                return Err(EngineError::NoSuchAccount);
            }
            for id in ids {
                let record = store::find_mut(data, *id).ok_or(EngineError::NoSuchAccount)?;
                if member {
                    record.account.join(group);
                } else {
                    record.account.leave(group);
                }
            }
            if member {
                // A group its last account leaves is kept.
                data.grouping.config_mut(group);
            } else {
                let config = data.grouping.config_mut(group);
                config.assigned.retain(|id, _| !ids.contains(id));
                config.places.retain(|id, _| !ids.contains(id));
                config.windows.retain(|id, _| !ids.contains(id));
            }
            Ok(())
        })
        .await?
    }

    /// A new group of the accounts that run now, with their games and windows.
    pub async fn group_from_running(&self, name: &str) -> Result<String, EngineError> {
        let running = self.running_now().await?;
        if running.is_empty() {
            return Err(refused("No account is running."));
        }
        self.change(|data| {
            let name = free_name(data, name, None)?;
            for (id, target, window) in running {
                if let Some(record) = store::find_mut(data, id) {
                    record.account.join(&name);
                    let config = data.grouping.config_mut(&name);
                    config.places.insert(id, target);
                    config.windows.extend(window.map(|rect| (id, rect)));
                }
            }
            Ok(name)
        })
        .await?
    }

    /// Notes where the windows of the group's running accounts are, for the
    /// next launch of the group. Returns how many.
    pub async fn save_group_windows(&self, group: &str) -> Result<usize, EngineError> {
        let running = self.running_now().await?;
        self.change(|data| {
            known(data, group)?;
            let mut count = 0;
            for (id, _, window) in running {
                let member = store::find(data, id).is_some_and(|r| r.account.is_in(group));
                if let Some(rect) = window.filter(|_| member) {
                    data.grouping.config_mut(group).windows.insert(id, rect);
                    count += 1;
                }
            }
            Ok(count)
        })
        .await?
    }

    pub async fn save_group_config(&self, mut config: GroupConfig) -> Result<(), EngineError> {
        let rotation = &mut config.rotation;
        for name in [&mut rotation.done_group, &mut rotation.source_group] {
            *name = name.take().filter(|name| !name.trim().is_empty());
            if name.as_ref().is_some_and(|n| !good_name(n)) {
                return Err(refused("A group name has at most 50 characters."));
            }
        }
        if rotation.done_group.as_ref() == Some(&config.group) {
            return Err(refused("The done group must be another group."));
        }
        if rotation.done_group.is_some() && rotation.done_group == rotation.source_group {
            return Err(refused(
                "Finished accounts cannot go to the group replacements come from.",
            ));
        }
        rotation.source_group = rotation.source_group.take().filter(|n| *n != config.group);
        if let Some(cap) = config.fps_cap
            && !(5..=240).contains(&cap)
        {
            return Err(refused("The FPS cap must be between 5 and 240."));
        }
        self.change(|data| {
            // A late save must not bring a renamed or removed group back.
            known(data, &config.group)?;
            let configs = &mut data.grouping.configs;
            match configs.iter_mut().find(|c| c.group == config.group) {
                Some(existing) => *existing = config,
                None => configs.push(config),
            }
            data.grouping.prune();
            Ok(())
        })
        .await?
    }

    /// Whether marking this account can make Suigin close a client, start
    /// another or remove the account.
    pub fn done_acts_on_clients(&self, id: AccountId) -> Result<bool, EngineError> {
        self.store.read(|data| {
            let Some(record) = store::find(data, id) else {
                return false;
            };
            // Every group it is in, even if it plays for another one now.
            let acts = record.account.groups().any(|group| {
                let switch = data.schedules.switch(group);
                let config = data.grouping.config(group);
                switch.is_some_and(|s| s.enabled) || config.is_some_and(|c| c.rotation.enabled)
            });
            acts || data.settings.general.remove_finished
        })
    }
}
