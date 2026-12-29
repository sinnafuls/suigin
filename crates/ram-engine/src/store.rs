//! The open vault: in-memory state plus saving.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ram_core::traits::{CookieSink, Vault, VaultData, VaultKey};
use ram_core::{AccountId, AccountRecord, ApiError, Credential, SecretString, VaultError};
use tokio::sync::Notify;

use crate::EngineError;

struct Open {
    data: VaultData,
    key: VaultKey,
    /// Changed since the last successful save.
    dirty: bool,
    /// Changed in a way not worth a backup, such as the progress of a timed
    /// switch.
    unbacked: bool,
    /// The last rotation of each account.
    rotations: HashMap<AccountId, Rotation>,
}

struct Rotation {
    sent: SecretString,
    fresh: SecretString,
}

impl Open {
    fn new(data: VaultData, key: VaultKey) -> Self {
        Self {
            dirty: data.converted,
            data,
            key,
            unbacked: false,
            rotations: HashMap::new(),
        }
    }
}

/// Writes converted data at once and keeps the file from before apart from
/// rotation, because the older version cannot read all of the new one. What
/// fails is tried again by the next save.
fn keep_old_layout(vault: &dyn Vault, mut data: VaultData, key: &VaultKey) -> VaultData {
    if !data.converted {
        return data;
    }
    let kept = vault.save(&data, key).and_then(|()| {
        data.converted = false;
        let newest = vault.backups()?.into_iter().next();
        vault.pin_backup(&newest.ok_or(VaultError::VerifyFailed)?.name)
    });
    if let Err(error) = kept {
        tracing::warn!(%error, "the account file from before the update was not kept apart");
    }
    data
}

/// Create this first and pass it to the web client as its [`CookieSink`], so
/// that a rotated cookie is in memory before the call that caused it returns.
pub struct Store {
    vault: Arc<dyn Vault>,
    open: Mutex<Option<Open>>,
    /// Saves run one at a time, each taking its snapshot after the last ended.
    saving: Arc<tokio::sync::Mutex<()>>,
    pub(crate) rotated: Notify,
}

impl Store {
    pub fn new(vault: Arc<dyn Vault>) -> Arc<Self> {
        Arc::new(Self {
            vault,
            open: Mutex::new(None),
            saving: Arc::default(),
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
                    let data = vault.open(&used)?;
                    Ok(keep_old_layout(vault, data, &used))
                } else if !vault.backups()?.is_empty() {
                    // Never an empty file over accounts that a backup still has.
                    Err(VaultError::Corrupt("the file is missing"))
                } else {
                    let data = VaultData::default();
                    vault.save(&data, &used).map(|()| data)
                }
            })
            .await??;
        *self.state() = Some(Open::new(data, key));
        Ok(())
    }

    /// Makes a backup the live file and opens it, changed by `prepare` before
    /// anyone can read it. The change is for the next save. `false` when a file
    /// is open already, which is what restoring a backup is for.
    pub(crate) async fn recover(
        self: &Arc<Self>,
        name: String,
        key: VaultKey,
        prepare: impl FnOnce(&mut VaultData),
    ) -> Result<bool, EngineError> {
        let _saving = self.saving.lock().await;
        if self.state().is_some() {
            return Ok(false);
        }
        let (mut data, key) = self
            .blocking(move |vault| {
                vault.recover(&name, &key)?;
                // A password typed for a copy that has none must not end up
                // protecting it.
                let key = if vault.needs_password()? {
                    key
                } else {
                    VaultKey::WindowsUser
                };
                vault.open(&key).map(|data| (data, key))
            })
            .await??;
        prepare(&mut data);
        let mut open = Open::new(data, key);
        // The backup still holds this version, so the next save needs no other.
        open.unbacked = true;
        *self.state() = Some(open);
        Ok(true)
    }

    /// Puts an unreadable file and its backups aside, for a fresh start.
    pub(crate) async fn set_aside(self: &Arc<Self>) -> Result<(), EngineError> {
        let _saving = self.saving.lock().await;
        if self.state().is_some() {
            return Err(VaultError::InUse.into());
        }
        Ok(self.blocking(|vault| vault.set_aside()).await??)
    }

    pub(crate) fn read<T>(&self, look: impl FnOnce(&VaultData) -> T) -> Result<T, EngineError> {
        self.state()
            .as_ref()
            .map(|open| look(&open.data))
            .ok_or(EngineError::Locked)
    }

    /// Changes the data in memory only, for the next save. `change` returns
    /// `None` when it changed nothing.
    pub(crate) fn stage<T>(
        &self,
        change: impl FnOnce(&mut VaultData) -> Option<T>,
    ) -> Result<Option<T>, EngineError> {
        let mut state = self.state();
        let open = state.as_mut().ok_or(EngineError::Locked)?;
        let result = change(&mut open.data);
        open.dirty |= result.is_some();
        Ok(result)
    }

    /// Changes a timed switch's progress in memory, for the next save, which
    /// takes no backup if nothing else changed. `change` returns whether it
    /// changed something.
    pub(crate) fn stage_progress(&self, change: impl FnOnce(&mut VaultData) -> bool) {
        if let Some(open) = self.state().as_mut() {
            open.unbacked |= change(&mut open.data);
        }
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

    /// Runs a write on a blocking thread that keeps the save lock until it is
    /// done, so a caller that gives up cannot lose the outcome or let an older
    /// write finish after a newer one.
    async fn write<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> Result<T, EngineError> + Send + 'static,
    ) -> Result<T, EngineError> {
        let saving = Arc::clone(&self.saving).lock_owned().await;
        let store = Arc::clone(self);
        let task = tokio::task::spawn_blocking(move || {
            let _saving = saving;
            work(&store)
        });
        task.await.unwrap_or_else(|_| {
            // It may have stopped between taking the changes and writing them.
            if let Some(open) = self.state().as_mut() {
                open.dirty = true;
            }
            Err(EngineError::TaskFailed)
        })
    }

    /// Writes unsaved changes, if there are any.
    pub(crate) async fn save(self: &Arc<Self>) -> Result<(), EngineError> {
        self.write(|store| {
            let (data, key, dirty) = {
                let mut state = store.state();
                let open = state.as_mut().ok_or(EngineError::Locked)?;
                if !open.dirty && !open.unbacked {
                    return Ok(());
                }
                let dirty = std::mem::take(&mut open.dirty);
                open.unbacked = false;
                (open.data.clone(), open.key.clone(), dirty)
            };
            let saved = if dirty {
                store.vault.save(&data, &key)
            } else {
                store.vault.save_progress(&data, &key)
            };
            if saved.is_err()
                && let Some(open) = store.state().as_mut()
            {
                open.dirty |= dirty;
                open.unbacked = true;
            }
            Ok(saved?)
        })
        .await
    }

    /// Saves unsaved changes, then saves once more: every save keeps the
    /// version before it, so the newest backup holds what is there now. That
    /// backup is read back, and kept apart from rotation, before this succeeds.
    pub(crate) async fn back_up(self: &Arc<Self>) -> Result<(), EngineError> {
        self.save().await?;
        self.write(|store| {
            let (data, key) = {
                let state = store.state();
                let open = state.as_ref().ok_or(EngineError::Locked)?;
                (open.data.clone(), open.key.clone())
            };
            store.vault.save(&data, &key)?;
            let newest = store.vault.backups()?.into_iter().next();
            let newest = newest.ok_or(VaultError::VerifyFailed)?;
            let kept = store.vault.open_backup(&newest.name, &key)?;
            let held = data.accounts.iter().all(|record| {
                let id = record.account.id;
                kept.accounts.iter().any(|k| k.account.id == id)
            });
            if !held {
                return Err(VaultError::VerifyFailed.into());
            }
            // Later saves must not rotate it out.
            Ok(store.vault.pin_backup(&newest.name)?)
        })
        .await
    }

    /// Re-encrypts the file and its backups under a new key. The old key stays
    /// in use if the file cannot be written. Returns the backups that are still
    /// under their old protection.
    pub(crate) async fn change_key(
        self: &Arc<Self>,
        key: VaultKey,
    ) -> Result<Result<Vec<String>, VaultError>, EngineError> {
        self.write(move |store| {
            let (data, old) = {
                let mut state = store.state();
                let open = state.as_mut().ok_or(EngineError::Locked)?;
                open.dirty = false;
                (open.data.clone(), open.key.clone())
            };
            let saved = store.vault.save(&data, &key);
            if let Some(open) = store.state().as_mut() {
                match saved {
                    Ok(()) => open.key = key.clone(),
                    Err(_) => open.dirty = true,
                }
            }
            saved?;
            Ok(store.vault.reseal_backups(&old, &key))
        })
        .await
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
    fn cookie_rotated(&self, account: AccountId, sent: &SecretString, cookie: SecretString) {
        let mut state = self.state();
        let Some(open) = state.as_mut() else {
            return;
        };
        let Some(record) = find_mut(&mut open.data, account) else {
            return;
        };
        let Some(current) = &record.cookie else {
            return;
        };
        let same = |a: &SecretString, b: &SecretString| a.expose() == b.expose();
        // Either the reply is for the current cookie, or for the one that the
        // current cookie itself replaced: of two replies to parallel requests
        // the later one wins. Anything older, or from before a sign-in, is
        // dropped.
        let applies = same(current, sent)
            || open
                .rotations
                .get(&account)
                .is_some_and(|last| same(&last.fresh, current) && same(&last.sent, sent));
        if !applies {
            return;
        }
        let rotation = Rotation {
            sent: sent.clone(),
            fresh: cookie.clone(),
        };
        open.rotations.insert(account, rotation);
        record.cookie = Some(cookie);
        open.dirty = true;
        self.rotated.notify_one();
    }
}

pub(crate) fn find(data: &VaultData, id: AccountId) -> Option<&AccountRecord> {
    data.accounts.iter().find(|r| r.account.id == id)
}

pub(crate) fn find_mut(data: &mut VaultData, id: AccountId) -> Option<&mut AccountRecord> {
    data.accounts.iter_mut().find(|r| r.account.id == id)
}
