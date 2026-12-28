//! The watcher's settings in old account files and in imports.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::time::Duration;

use ram_core::instance::{RestartOverride, WatchRules};
use ram_core::traits::{LegacyImporter, Vault, VaultKey};
use ram_vault::{FileVault, LegacyFiles};

#[test]
fn an_older_account_file_opens_with_every_new_rule_off() {
    let dir = tempfile::tempdir().unwrap();
    // Written before any of these fields existed.
    let old = include_bytes!("fixtures/v1-password.ram");
    fs::write(dir.path().join("vault.ram"), old).unwrap();
    let vault = FileVault::new(dir.path().to_owned());
    let data = vault.open(&VaultKey::Password("FAKE-PASS".into())).unwrap();
    for record in &data.accounts {
        assert_eq!(record.account.restart, RestartOverride::Global);
    }
    let watch = &data.settings.watch;
    assert!(!watch.close_not_responding && !watch.timed_close);
    assert_eq!(watch.close_unjoined_after, None);
    assert_eq!(watch.close_above_memory_load, None);
    assert_eq!(watch.memory_cooldown, Duration::from_secs(60));
    assert_eq!(watch.restart_every_hours, None);
    assert_eq!(watch.minimise_every, None);
}

fn import(ini: &str) -> (WatchRules, String) {
    let dir = tempfile::tempdir().unwrap();
    let accounts = include_bytes!("../../../docs/legacy-vectors/plain.AccountData.json");
    let path = dir.path().join("AccountData.json");
    fs::write(&path, accounts).unwrap();
    fs::write(dir.path().join("RAMSettings.ini"), ini).unwrap();
    let found = LegacyFiles::new().preview(&path, None).unwrap();
    (found.data.settings.watch, format!("{:?}", found.problems))
}

#[test]
fn an_import_keeps_the_timers_and_leaves_timed_closing_off() {
    let (watch, problems) = import(
        "[AccountControl]\r\nAutoMinimizeEnabled=true\r\nAutoMinimizeInterval=45\r\n\
         AutoCloseEnabled=true\r\nAutoCloseInterval=90\r\nAutoCloseType=1\r\n",
    );
    assert_eq!(watch.minimise_every, Some(Duration::from_secs(45)));
    assert!(!watch.timed_close);
    assert_eq!(watch.timed_close_after, Duration::from_secs(90 * 60));
    assert!(watch.timed_close_all);
    assert!(problems.contains("on a timer"), "{problems}");

    let (watch, problems) = import("[AccountControl]\r\nAutoMinimizeInterval=45\r\n");
    assert_eq!(watch.minimise_every, None);
    assert!(!problems.contains("on a timer"), "{problems}");
}
