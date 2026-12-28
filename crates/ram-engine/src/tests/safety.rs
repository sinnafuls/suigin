//! Changes and accounts that must survive dropped callers and late replies.

use std::sync::atomic::{AtomicBool, Ordering};

use ram_core::VaultError;
use ram_core::mock::{MemoryVault, MockApi};
use ram_core::traits::{AuthApi, CookieSink, Vault};

use super::*;

/// Once armed, the next save waits to be released and then fails.
#[derive(Default)]
struct Stalling {
    inner: MemoryVault,
    armed: AtomicBool,
    entered: AtomicBool,
    release: AtomicBool,
}

impl Vault for Stalling {
    fn exists(&self) -> bool {
        self.inner.exists()
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        self.inner.needs_password()
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open(key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.entered.store(true, Ordering::SeqCst);
            while !self.release.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            return Err(VaultError::VerifyFailed);
        }
        self.inner.save(data, key)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        self.inner.backups()
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open_backup(name, key)
    }
}

/// Backups, but no sign of a live file.
struct OnlyBackups;

impl Vault for OnlyBackups {
    fn exists(&self) -> bool {
        false
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn open(&self, _: &VaultKey) -> Result<VaultData, VaultError> {
        Err(VaultError::InUse)
    }
    fn save(&self, _: &VaultData, _: &VaultKey) -> Result<(), VaultError> {
        panic!("an empty vault was saved over the backups");
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        Ok(vec![Backup {
            name: "1".into(),
            taken_at: OffsetDateTime::UNIX_EPOCH,
            bytes: 1,
        }])
    }
    fn open_backup(&self, _: &str, _: &VaultKey) -> Result<VaultData, VaultError> {
        Err(VaultError::InUse)
    }
}

#[tokio::test]
async fn unlock_never_creates_an_empty_vault_beside_backups() {
    let store = Store::new(Arc::new(OnlyBackups));
    let engine = Engine::new(store, Arc::new(MockApi::default()), Arc::new(NoImporter));
    let opened = engine.unlock(VaultKey::WindowsUser).await;
    assert!(matches!(
        opened,
        Err(EngineError::Vault(VaultError::Corrupt(_)))
    ));
    assert!(matches!(engine.accounts(), Err(EngineError::Locked)));
}

/// Drops the caller of `change` while its save is stuck, then lets it fail.
async fn drop_the_caller_mid_save<F>(
    change: impl FnOnce(Arc<Engine>) -> F,
) -> (Arc<Engine>, Arc<Stalling>)
where
    F: Future<Output = Result<(), EngineError>> + Send + 'static,
{
    let vault = Arc::new(Stalling::default());
    let store = Store::new(vault.clone());
    let engine = Engine::new(store, Arc::new(MockApi::default()), Arc::new(NoImporter));
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    vault.armed.store(true, Ordering::SeqCst);
    let caller = tokio::spawn(change(engine.clone()));
    while !vault.entered.load(Ordering::SeqCst) {
        tokio::task::yield_now().await;
    }
    caller.abort();
    let _ = caller.await;
    vault.release.store(true, Ordering::SeqCst);
    (engine, vault)
}

#[tokio::test]
async fn a_change_survives_a_dropped_caller_and_a_failed_write() {
    let (engine, vault) = drop_the_caller_mid_save(|engine| async move {
        let mut settings = engine.settings()?;
        settings.general.hide_usernames = true;
        engine.set_settings(settings).await
    })
    .await;
    engine.flush().await.unwrap();
    let saved = vault.open(&VaultKey::WindowsUser).unwrap();
    assert!(saved.settings.general.hide_usernames);
}

#[tokio::test]
async fn a_failed_key_change_with_a_dropped_caller_loses_nothing() {
    let (engine, vault) = drop_the_caller_mid_save(|engine| async move {
        engine
            .change_key(VaultKey::Password("FAKE-PASS".into()))
            .await
    })
    .await;
    // The first run saved once; the retry after the failure is the second.
    engine.flush().await.unwrap();
    assert_eq!(vault.backups().unwrap().len(), 1);
    assert!(!vault.needs_password().unwrap());
}

#[tokio::test]
async fn a_late_rotation_never_replaces_a_newer_sign_in() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    let rotate = |sent: &str, fresh: &str| {
        rig.engine
            .store
            .cookie_rotated(id, &sent.into(), fresh.into());
        let now = rig.engine.store.credential(id).unwrap();
        now.cookie.expose().clone()
    };
    assert_eq!(rotate("FAKE-COOKIE-1", "FAKE-B"), "FAKE-B");
    // A parallel request, sent before the first reply arrived.
    assert_eq!(rotate("FAKE-COOKIE-1", "FAKE-C"), "FAKE-C");
    assert_eq!(rotate("FAKE-C", "FAKE-D"), "FAKE-D");
    // Two steps behind.
    assert_eq!(rotate("FAKE-COOKIE-1", "FAKE-LATE"), "FAKE-D");

    let user = rig
        .api
        .validate(&"FAKE-COOKIE-1".into())
        .await
        .unwrap()
        .user;
    rig.api
        .users
        .lock()
        .unwrap()
        .insert("FAKE-SIGNED-IN".into(), user);
    rig.engine
        .sign_in_again(id, "FAKE-SIGNED-IN".into())
        .await
        .unwrap();
    assert_eq!(rotate("FAKE-D", "FAKE-LATE"), "FAKE-SIGNED-IN");
    assert_eq!(rotate("FAKE-C", "FAKE-LATE"), "FAKE-SIGNED-IN");
}

#[tokio::test]
async fn a_new_key_reaches_the_backups_and_names_those_it_could_not() {
    let password = VaultKey::Password("FAKE-PASS".into());
    let api = Arc::new(MockApi::default());

    let vault = Arc::new(MemoryVault::default());
    let engine = Engine::new(Store::new(vault.clone()), api.clone(), Arc::new(NoImporter));
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    engine.change_key(password.clone()).await.unwrap();
    for backup in vault.backups().unwrap() {
        assert!(matches!(
            vault.open_backup(&backup.name, &VaultKey::WindowsUser),
            Err(VaultError::PasswordRequired)
        ));
    }

    // `Stalling` cannot reseal, so every backup is reported.
    let store = Store::new(Arc::new(Stalling::default()));
    let engine = Engine::new(store, api, Arc::new(NoImporter));
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    let mut events = engine.events();
    engine.change_key(password).await.unwrap();
    let Ok(Event::Notice { message, .. }) = events.try_recv() else {
        panic!("no notice");
    };
    assert!(message.contains("old protection"), "{message}");
}

#[tokio::test]
async fn presence_is_asked_as_an_account_that_works() {
    let rig = Rig::new().await;
    let first = rig
        .engine
        .add_by_cookie("FAKE-COOKIE-1".into())
        .await
        .unwrap();
    rig.engine
        .add_by_cookie("FAKE-COOKIE-2".into())
        .await
        .unwrap();
    let asked = || {
        let calls = rig.api.calls();
        calls.iter().filter(|call| **call == "presence").count()
    };
    let mut events = rig.engine.events();
    rig.engine.refresh_presence().await.unwrap();
    assert_eq!(asked(), 1);
    assert!(matches!(events.try_recv(), Ok(Event::Presence { .. })));

    // The first is refused: the second asks, and nothing is held against it.
    rig.api.users.lock().unwrap().remove("FAKE-COOKIE-1");
    rig.engine.refresh_presence().await.unwrap();
    assert_eq!(asked(), 3);
    let accounts = rig.engine.accounts().unwrap();
    let account = accounts.iter().find(|a| a.id == first).unwrap();
    assert!(!account.state.blocks_launch());

    // Nobody is accepted: an error, but not that an account is signed out.
    rig.api.users.lock().unwrap().clear();
    assert!(matches!(
        rig.engine.refresh_presence().await,
        Err(EngineError::Api(ApiError::Unexpected { status: 401, .. }))
    ));
}
