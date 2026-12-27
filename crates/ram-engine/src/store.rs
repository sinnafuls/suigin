//! The open vault: in-memory state plus saving.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ram_core::traits::{CookieSink, Vault, VaultData, VaultKey};
use ram_core::{AccountId, AccountRecord, ApiError, Credential, SecretString};
use tokio::sync::Notify;

use crate::EngineError;

struct Open {
    data: VaultData,
    key: VaultKey,
    /// Changed since the last successful save.
    dirty: bool,
}

/// Create this first and pass it to the web client as its [`CookieSink`], so
/// that a rotated cookie is in memory before the call that caused it returns.
pub struct Store {
    vault: Arc<dyn Vault>,
    open: Mutex<Option<Open>>,
    /// Saves run one at a time, each taking its snapshot after the last ended.
    saving: tokio::sync::Mutex<()>,
    pub(crate) rotated: Notify,
}

impl Store {
    pub fn new(vault: Arc<dyn Vault>) -> Arc<Self> {
        Arc::new(Self {
            vault,
            open: Mutex::new(None),
            saving: tokio::sync::Mutex::new(()),
            rotated: Notify::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&dyn Vault) -> T + Send + 'static,
    ) -> Result<T, EngineError> {
        let vault = Arc::clone(&self.vault);
        tokio::task::spawn_blocking(move || work(&*vault))
            .await
            .map_err(|_| EngineError::TaskFailed)
    }

    /// Opens the vault, or creates an empty one under `key` on first run.
    pub(crate) async fn unlock(self: &Arc<Self>, key: VaultKey) -> Result<(), EngineError> {
        let _saving = self.saving.lock().await;
        if self.state().is_some() {
            return Ok(());
        }
        let used = key.clone();
        let data = self
            .blocking(move |vault| {
                if vault.exists() {
                    vault.open(&used)
                } else {
                    let data = VaultData::default();
                    vault.save(&data, &used).map(|()| data)
                }
            })
            .await??;
        *self.state() = Some(Open {
            data,
            key,
            dirty: false,
        });
        Ok(())
    }

    pub(crate) fn read<T>(&self, look: impl FnOnce(&VaultData) -> T) -> Result<T, EngineError> {
        self.state()
            .as_ref()
            .map(|open| look(&open.data))
            .ok_or(EngineError::Locked)
    }

    /// Changes the data in memory and saves it. When saving fails the change
    /// stays in memory and the next save retries it.
    pub(crate) async fn update<T>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut VaultData) -> T,
    ) -> Result<T, EngineError> {
        let result = {
            let mut state = self.state();
            let open = state.as_mut().ok_or(EngineError::Locked)?;
            open.dirty = true;
            change(&mut open.data)
        };
        self.save().await?;
        Ok(result)
    }

    /// Writes unsaved changes, if there are any.
    pub(crate) async fn save(self: &Arc<Self>) -> Result<(), EngineError> {
        let _saving = self.saving.lock().await;
        let (data, key) = {
            let mut state = self.state();
            let open = state.as_mut().ok_or(EngineError::Locked)?;
            if !open.dirty {
                return Ok(());
            }
            open.dirty = false;
            (open.data.clone(), open.key.clone())
        };
        let saved = self.blocking(move |vault| vault.save(&data, &key)).await;
        let saved = saved.and_then(|result| result.map_err(Into::into));
        if saved.is_err()
            && let Some(open) = self.state().as_mut()
        {
            open.dirty = true;
        }
        saved
    }

    /// Re-encrypts under a new key. The old key stays in use if that fails.
    pub(crate) async fn change_key(self: &Arc<Self>, key: VaultKey) -> Result<(), EngineError> {
        let _saving = self.saving.lock().await;
        let data = {
            let mut state = self.state();
            let open = state.as_mut().ok_or(EngineError::Locked)?;
            open.dirty = false;
            open.data.clone()
        };
        let used = key.clone();
        let saved = self.blocking(move |vault| vault.save(&data, &used)).await;
        let saved = saved.and_then(|result| result.map_err(Into::into));
        if let Some(open) = self.state().as_mut() {
            match saved {
                Ok(()) => open.key = key,
                Err(_) => open.dirty = true,
            }
        }
        saved
    }

    pub(crate) fn credential(&self, id: AccountId) -> Result<Credential, EngineError> {
        self.read(|data| {
            let record = find(data, id).ok_or(EngineError::NoSuchAccount)?;
            let cookie = record.cookie.clone().ok_or(ApiError::SessionExpired)?;
            Ok(Credential {
                account: id,
                cookie,
            })
        })?
    }
}

impl CookieSink for Store {
    fn cookie_rotated(&self, account: AccountId, cookie: SecretString) {
        let mut state = self.state();
        let Some(open) = state.as_mut() else {
            return;
        };
        if let Some(record) = find_mut(&mut open.data, account) {
            record.cookie = Some(cookie);
            open.dirty = true;
            self.rotated.notify_one();
        }
    }
}

pub(crate) fn find(data: &VaultData, id: AccountId) -> Option<&AccountRecord> {
    data.accounts.iter().find(|r| r.account.id == id)
}

pub(crate) fn find_mut(data: &mut VaultData, id: AccountId) -> Option<&mut AccountRecord> {
    data.accounts.iter_mut().find(|r| r.account.id == id)
}
