//! The protected mark is kept, and data from before it reads as off.

#![allow(clippy::unwrap_used)]

use ram_core::traits::{Vault, VaultData, VaultKey};
use ram_core::{Account, AccountRecord};
use ram_vault::FileVault;

const KEY: VaultKey = VaultKey::WindowsUser;

#[test]
fn the_mark_survives_a_save_and_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let vault = FileVault::new(dir.path().to_path_buf());
    let record = |protected| AccountRecord {
        account: Account {
            protected,
            ..Account::default()
        },
        cookie: None,
        password: None,
    };
    let data = VaultData {
        accounts: vec![record(true), record(false)],
        ..VaultData::default()
    };
    vault.save(&data, &KEY).unwrap();
    let read = vault.open(&KEY).unwrap();
    let marks: Vec<bool> = read.accounts.iter().map(|r| r.account.protected).collect();
    assert_eq!(marks, [true, false]);
}

#[test]
fn an_account_saved_before_the_mark_is_not_protected() {
    let mut old = serde_json::to_value(Account::default()).unwrap();
    old.as_object_mut().unwrap().remove("protected");
    assert!(!serde_json::from_value::<Account>(old).unwrap().protected);
}
