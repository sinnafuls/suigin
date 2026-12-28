//! Account states in old account files, and what an import turns on.

use std::fs;

use ram_core::traits::{LegacyImporter, Vault, VaultKey};
use ram_core::{AccountState, StateKind};
use ram_vault::{FileVault, LegacyFiles};

#[test]
fn an_account_file_from_before_states_opens_with_every_account_ok() {
    let dir = tempfile::tempdir().unwrap();
    let old = include_bytes!("fixtures/v1-password.ram");
    fs::write(dir.path().join("vault.ram"), old).unwrap();
    let vault = FileVault::new(dir.path().to_owned());
    let key = VaultKey::Password("FAKE-PASS".into());
    let mut data = vault.open(&key).unwrap();
    assert!(!data.accounts.is_empty());
    for record in &data.accounts {
        assert_eq!(record.account.state, AccountState::default());
        assert_eq!(record.account.last_check, None);
    }
    assert!(!data.settings.general.auto_refresh_risk_accepted);

    data.accounts[0].account.state.kind = StateKind::NeedsSecurityCheck;
    vault.save(&data, &key).unwrap();
    let again = vault.open(&key).unwrap();
    assert_eq!(again.accounts[0].account, data.accounts[0].account);
}

#[test]
fn an_import_leaves_automatic_cookie_refresh_off_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let accounts = include_bytes!("../../../docs/legacy-vectors/plain.AccountData.json");
    let path = dir.path().join("AccountData.json");
    fs::write(&path, accounts).unwrap();
    let ini = "[General]\r\nAutoCookieRefresh=true\r\n";
    fs::write(dir.path().join("RAMSettings.ini"), ini).unwrap();
    let found = LegacyFiles::new().preview(&path, None).unwrap();
    let general = &found.data.settings.general;
    assert!(!general.auto_refresh_cookies);
    assert!(!general.auto_refresh_risk_accepted);
    let problems = format!("{:?}", found.problems);
    assert!(problems.contains("automatic cookie refresh"), "{problems}");
}
