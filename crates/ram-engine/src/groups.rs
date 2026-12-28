//! Server pools and what a group does with them. Launching a group and
//! rotation are in `clients/rotation.rs`.

use ram_core::groups::{GroupConfig, Grouping, MAX_NAME_CHARS, MAX_POOLS, ServerPool};
use ram_core::{AccountId, ApiError};
use uuid::Uuid;

use crate::{Engine, EngineError, store};

fn refused(why: &'static str) -> EngineError {
    ApiError::InvalidInput(why).into()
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
            data.grouping.prune(&mut data.sessions);
            Ok(())
        })
        .await?
    }

    pub async fn remove_pool(&self, id: Uuid) -> Result<(), EngineError> {
        self.change(|data| {
            data.grouping.pools.retain(|p| p.id != id);
            data.grouping.prune(&mut data.sessions);
        })
        .await
    }

    pub async fn save_group_config(&self, mut config: GroupConfig) -> Result<(), EngineError> {
        let done = config.rotation.done_group.take();
        config.rotation.done_group = done.filter(|name| !name.trim().is_empty());
        if let Some(done) = &config.rotation.done_group {
            if done.chars().count() > MAX_NAME_CHARS {
                return Err(refused("A group name has at most 50 characters."));
            }
            if *done == config.group {
                return Err(refused("The done group must be another group."));
            }
        }
        self.change(|data| {
            let configs = &mut data.grouping.configs;
            match configs.iter_mut().find(|c| c.group == config.group) {
                Some(existing) => *existing = config,
                None => configs.push(config),
            }
            data.grouping.prune(&mut data.sessions);
        })
        .await
    }

    /// Whether marking this account can make Suigin close a client, start
    /// another or remove the account.
    pub fn done_acts_on_clients(&self, id: AccountId) -> Result<bool, EngineError> {
        self.store.read(|data| {
            let Some(record) = store::find(data, id) else {
                return false;
            };
            let group = &record.account.group;
            let switched = data.schedules.switch(group).is_some_and(|s| s.enabled);
            let rotated = data
                .grouping
                .config(group)
                .is_some_and(|c| c.rotation.enabled);
            let in_session = data
                .sessions
                .iter()
                .any(|s| s.rotation.enabled && s.entries.iter().any(|entry| entry.account == id));
            switched || rotated || in_session || data.settings.general.remove_finished
        })
    }
}
