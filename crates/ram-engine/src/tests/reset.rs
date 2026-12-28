//! Settings that arrive with a file never turn on what needs a notice first.

use ram_core::settings::ApiScope;
use ram_core::settings::Settings;

use super::*;

/// A memory vault that can also recover.
#[derive(Default)]
struct Recovering(MemoryVault);

impl Vault for Recovering {
    fn exists(&self) -> bool {
        self.0.exists()
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        self.0.needs_password()
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.0.open(key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        self.0.save(data, key)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        self.0.backups()
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.0.open_backup(name, key)
    }
    fn recover(&self, name: &str, key: &VaultKey) -> Result<(), VaultError> {
        self.0.save(&self.0.open_backup(name, key)?, key)
    }
}

/// Everything that needs a notice, on, beside one setting that needs none.
fn risky() -> Settings {
    let mut settings = Settings::default();
    settings.launch.multi_instance = true;
    settings.launch.multi_instance_risk_accepted = true;
    settings.launch.hold_client_cookie_file = true;
    settings.api.enabled = true;
    settings.api.scopes = vec![ApiScope::ReadAccounts, ApiScope::ReadCookies];
    settings.general.auto_refresh_cookies = true;
    settings.general.auto_refresh_risk_accepted = true;
    settings.general.hide_usernames = true;
    settings.regions.enabled = true;
    settings.regions.notice_accepted = true;
    settings
}

fn quiet() -> Settings {
    let mut settings = Settings::default();
    settings.api.scopes = vec![ApiScope::ReadAccounts];
    settings.general.hide_usernames = true;
    settings
}

async fn engine_on(vault: &Arc<Recovering>) -> Arc<Engine> {
    let store = Store::new(vault.clone());
    Engine::new(store, Arc::new(MockApi::default()), Arc::new(NoImporter))
}

/// A vault whose newest backup, named "1", has the risky settings and no
/// schedule.
async fn vault_with_risky_backup() -> (Arc<Recovering>, Arc<Engine>) {
    let vault = Arc::new(Recovering::default());
    let engine = engine_on(&vault).await;
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    engine.set_settings(risky()).await.unwrap();
    engine.set_settings(risky()).await.unwrap();
    assert!(!engine.schedules().unwrap().any_enabled());
    (vault, engine)
}

#[tokio::test]
async fn imported_settings_arrive_with_the_risky_ones_off() {
    let rig = Rig::new().await;
    let mut preview = ImportPreview::default();
    preview.data.settings = risky();
    rig.engine.commit_import(preview, true).await.unwrap();
    assert_eq!(rig.engine.settings().unwrap(), quiet());
}

#[tokio::test]
async fn an_import_without_settings_leaves_the_current_ones() {
    let rig = Rig::new().await;
    rig.engine.set_settings(risky()).await.unwrap();
    let preview = ImportPreview::default();
    rig.engine.commit_import(preview, false).await.unwrap();
    assert_eq!(rig.engine.settings().unwrap(), risky());
}

#[tokio::test]
async fn a_restored_backup_turns_the_risky_settings_off() {
    let (vault, engine) = vault_with_risky_backup().await;
    engine
        .restore_backup("1".into(), VaultKey::WindowsUser)
        .await
        .unwrap();
    assert_eq!(engine.settings().unwrap(), quiet());
    let saved = vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.settings, quiet());
}

#[tokio::test]
async fn a_recovered_file_turns_the_risky_settings_off_and_unlocking_does_not() {
    let (vault, engine) = vault_with_risky_backup().await;
    drop(engine);
    let unlocked = engine_on(&vault).await;
    unlocked.unlock(VaultKey::WindowsUser).await.unwrap();
    assert_eq!(unlocked.settings().unwrap(), risky());

    let recovered = engine_on(&vault).await;
    recovered
        .recover("1".into(), VaultKey::WindowsUser)
        .await
        .unwrap();
    assert_eq!(recovered.settings().unwrap(), quiet());
    let saved = vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.settings, quiet());
}
