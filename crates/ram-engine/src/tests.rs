use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ram_core::VaultError;
use ram_core::mock::{MemoryVault, MockApi};
use ram_core::traits::{AuthApi, CookieSink, Vault};

use super::*;

mod export;
mod refused;
mod reset;
mod safety;

/// A vault whose saves can be made to fail.
#[derive(Default)]
struct FlakyVault {
    inner: MemoryVault,
    broken: AtomicBool,
}

impl Vault for FlakyVault {
    fn write_export(
        &self,
        file: &Path,
        records: &[AccountRecord],
        password: &SecretString,
    ) -> Result<(), VaultError> {
        self.inner.write_export(file, records, password)
    }
    fn read_export(
        &self,
        file: &Path,
        password: &SecretString,
    ) -> Result<Vec<AccountRecord>, VaultError> {
        self.inner.read_export(file, password)
    }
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
        if self.broken.load(Ordering::SeqCst) {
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

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

struct Rig {
    engine: Arc<Engine>,
    api: Arc<MockApi>,
    vault: Arc<FlakyVault>,
}

impl Rig {
    async fn new() -> Self {
        let api = MockApi::default()
            .with_user("FAKE-COOKIE-1", 1, "fake_one")
            .with_user("FAKE-COOKIE-2", 2, "fake_two");
        let api = Arc::new(api);
        let vault = Arc::new(FlakyVault::default());
        let store = Store::new(vault.clone());
        let engine = Engine::new(store, api.clone(), Arc::new(NoImporter));
        engine.unlock(VaultKey::WindowsUser).await.unwrap();
        Self { engine, api, vault }
    }

    async fn add(&self, cookie: &str) -> AccountId {
        self.engine.add_by_cookie(cookie.into()).await.unwrap()
    }

    fn saved_cookie(&self, id: AccountId) -> Option<String> {
        let data = self.vault.open(&VaultKey::WindowsUser).unwrap();
        let cookie = store::find(&data, id)?.cookie.as_ref()?;
        Some(cookie.expose().clone())
    }
}

fn code() -> QuickLoginCode {
    QuickLoginCode::parse("FAKE12").unwrap()
}

#[tokio::test]
async fn nothing_works_while_locked() {
    let store = Store::new(Arc::new(MemoryVault::default()));
    let engine = Engine::new(store, Arc::new(MockApi::default()), Arc::new(NoImporter));
    assert_eq!(engine.vault_needs_password().await.unwrap(), None);
    assert!(matches!(engine.accounts(), Err(EngineError::Locked)));
}

#[tokio::test]
async fn adding_the_same_user_renews_and_keeps_details() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    rig.engine
        .edit_account(id, |a| a.alias = "Main".into())
        .await
        .unwrap();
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
        .insert("FAKE-COOKIE-1B".into(), user);

    assert_eq!(rig.add("FAKE-COOKIE-1B").await, id);
    let accounts = rig.engine.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].alias, "Main");
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-1B"));
}

#[tokio::test]
async fn signing_in_as_someone_else_is_refused() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    let result = rig.engine.sign_in_again(id, "FAKE-COOKIE-2".into()).await;
    assert!(matches!(result, Err(EngineError::WrongUser)));
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-1"));
}

#[tokio::test]
async fn removing_the_last_account_is_saved() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    rig.engine.remove_accounts(&[id]).await.unwrap();
    let saved = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    assert!(saved.accounts.is_empty());
}

#[tokio::test]
async fn a_failed_save_is_reported_and_retried() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    rig.vault.broken.store(true, Ordering::SeqCst);
    let result = rig
        .engine
        .edit_account(id, |a| a.alias = "New".into())
        .await;
    assert!(matches!(result, Err(EngineError::Vault(_))));
    rig.vault.broken.store(false, Ordering::SeqCst);
    rig.engine.flush().await.unwrap();
    let saved = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.accounts[0].account.alias, "New");
}

#[tokio::test]
async fn a_rotated_cookie_is_used_at_once_and_saved() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    rig.engine
        .store
        .cookie_rotated(id, &"FAKE-COOKIE-1".into(), "FAKE-COOKIE-NEW".into());
    let now = rig.engine.store.credential(id).unwrap();
    assert_eq!(now.cookie.expose(), "FAKE-COOKIE-NEW");
    let saved = async {
        while rig.saved_cookie(id).as_deref() != Some("FAKE-COOKIE-NEW") {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), saved)
        .await
        .unwrap();
}

#[tokio::test]
async fn sign_out_others_saves_the_replacement() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    rig.engine.sign_out_others(id).await.unwrap();
    assert_eq!(
        rig.saved_cookie(id).as_deref(),
        Some("FAKE-COOKIE-1-rotated")
    );
}

#[tokio::test]
async fn a_new_password_applies_and_a_failed_change_keeps_the_old_key() {
    let rig = Rig::new().await;
    rig.add("FAKE-COOKIE-1").await;
    let password = VaultKey::Password("FAKE-PASS".into());
    rig.vault.broken.store(true, Ordering::SeqCst);
    assert!(rig.engine.change_key(password.clone()).await.is_err());
    rig.vault.broken.store(false, Ordering::SeqCst);
    rig.engine.flush().await.unwrap();
    assert!(!rig.vault.needs_password().unwrap());

    rig.engine.change_key(password.clone()).await.unwrap();
    assert_eq!(rig.vault.open(&password).unwrap().accounts.len(), 1);
}

#[tokio::test]
async fn one_expired_account_does_not_stop_the_health_check() {
    let rig = Rig::new().await;
    let first = rig.add("FAKE-COOKIE-1").await;
    let second = rig.add("FAKE-COOKIE-2").await;
    rig.api.users.lock().unwrap().remove("FAKE-COOKIE-1");
    let mut events = rig.engine.events();
    rig.engine.check_health(&[first, second]).await.unwrap();
    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let Event::Health { account, health } = event {
            seen.push((account, health));
        }
    }
    assert_eq!(
        seen,
        [
            (first, SessionHealth::Expired),
            (second, SessionHealth::Healthy)
        ]
    );
}

#[tokio::test]
async fn a_cookie_rotated_during_a_check_is_kept() {
    let rig = Rig::new().await;
    let rotate = |to: &str| *rig.api.rotate_on_validate.lock().unwrap() = Some(to.into());
    rotate("FAKE-COOKIE-A");
    let id = rig.add("FAKE-COOKIE-1").await;
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-A"));
    rotate("FAKE-COOKIE-B");
    rig.engine.check_health(&[id]).await.unwrap();
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-B"));
}

#[tokio::test]
async fn quick_login_approves_only_when_told_and_survives_a_bad_code() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    rig.api.fail_next(ApiError::CodeInvalidOrExpired);
    let failed = rig.engine.look_up_code(id, code()).await;
    assert!(matches!(
        failed,
        Err(EngineError::Api(ApiError::CodeInvalidOrExpired))
    ));

    drop(rig.engine.look_up_code(id, code()).await.unwrap());
    assert!(!rig.api.calls().contains(&"approve"));

    let approval = rig.engine.look_up_code(id, code()).await.unwrap();
    assert_eq!(approval.device().device.as_deref(), Some("Fake device"));
    rig.engine.approve_code(approval).await.unwrap();
    assert_eq!(rig.api.calls().last(), Some(&"approve"));
}

#[tokio::test]
async fn an_approved_offer_adds_the_account() {
    let rig = Rig::new().await;
    let states = [OfferStatus::Created, OfferStatus::Validated];
    rig.api.offer_states.lock().unwrap().extend(states);
    let offer = rig.engine.create_offer().await.unwrap();
    while rig.engine.poll_offer(&offer).await.unwrap() != OfferStatus::Validated {}
    let id = rig.engine.finish_offer(offer).await.unwrap();
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-QUICK"));
}

#[tokio::test]
async fn import_never_overwrites_an_existing_account() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    let record = |user, name: &str| AccountRecord {
        account: Account {
            user_id: UserId(user),
            username: name.to_owned(),
            ..Account::default()
        },
        cookie: Some("FAKE-COOKIE-OLD".into()),
        password: None,
    };
    let mut preview = ImportPreview::default();
    preview.data.accounts = vec![
        record(1, "fake_one"),
        record(0, "FAKE_ONE"),
        record(3, "new"),
    ];
    let summary = rig.engine.commit_import(preview, false).await.unwrap();
    assert_eq!(
        summary,
        ImportSummary {
            added: 1,
            skipped: 2
        }
    );
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-1"));
}

#[tokio::test]
async fn moving_many_accounts_is_one_save() {
    let rig = Rig::new().await;
    let first = rig.add("FAKE-COOKIE-1").await;
    let second = rig.add("FAKE-COOKIE-2").await;
    let before = rig.vault.backups().unwrap().len();
    let groups = vec![(first, "Alts".to_owned()), (second, "Alts".to_owned())];
    rig.engine
        .arrange_accounts(&[second, first], groups)
        .await
        .unwrap();
    assert_eq!(rig.vault.backups().unwrap().len(), before + 1);
    let accounts = rig.engine.accounts().unwrap();
    assert_eq!([accounts[0].id, accounts[1].id], [second, first]);
    assert!(accounts.iter().all(|a| a.group == "Alts"));
}

#[tokio::test]
async fn a_new_api_token_replaces_the_old_one() {
    let rig = Rig::new().await;
    assert!(rig.engine.api_token().unwrap().is_none());
    let old = rig.engine.renew_api_token().await.unwrap();
    let new = rig.engine.renew_api_token().await.unwrap();
    assert_eq!(new.expose().len(), 64);
    assert_ne!(old.expose(), new.expose());
    let kept = rig.engine.api_token().unwrap().unwrap();
    assert_eq!(kept.expose(), new.expose());
}

#[tokio::test]
async fn a_changed_password_replaces_only_a_saved_one() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    let change = |new: &str| {
        let new = SecretString::from(new);
        async {
            rig.engine
                .change_password(id, &"FAKE-OLD".into(), new)
                .await
        }
    };
    change("FAKE-A").await.unwrap();
    assert!(rig.engine.reveal_password(id).unwrap().is_none());
    let mut settings = rig.engine.settings().unwrap();
    settings.general.save_passwords = true;
    rig.engine.set_settings(settings).await.unwrap();
    change("FAKE-B").await.unwrap();
    let saved = rig.engine.reveal_password(id).unwrap().unwrap();
    assert_eq!(saved.expose(), "FAKE-B");
}
