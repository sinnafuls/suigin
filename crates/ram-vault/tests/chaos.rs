//! Damage, denied writes and hostile import files, through the public API.

#![allow(clippy::unwrap_used)]

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use ram_core::traits::{LegacyImporter, Vault, VaultData, VaultKey};
use ram_core::{Account, AccountRecord, SecretString, VaultError};
use ram_vault::{FileVault, LegacyFiles};

const KEY: VaultKey = VaultKey::WindowsUser;

fn accounts(count: usize, tag: &str) -> VaultData {
    VaultData {
        accounts: (0..count)
            .map(|n| AccountRecord {
                account: Account {
                    username: format!("{tag}_{n}"),
                    ..Account::default()
                },
                cookie: Some(SecretString::new(format!("FAKE-COOKIE-{tag}-{n}"))),
                password: Some(SecretString::from("FAKE-PASSWORD")),
            })
            .collect(),
        ..VaultData::default()
    }
}

fn first_name(data: &VaultData) -> &str {
    &data.accounts[0].account.username
}

fn live(dir: &Path) -> PathBuf {
    dir.join("vault.ram")
}

/// A vault holding `old` then `new`, so it has one good backup.
fn two_saves(dir: &Path) -> FileVault {
    let vault = FileVault::new(dir.to_path_buf());
    vault.save(&accounts(1, "old"), &KEY).unwrap();
    vault.save(&accounts(1, "new"), &KEY).unwrap();
    vault
}

/// No half-written file is left anywhere in the folder.
fn assert_no_temps(dir: &Path) {
    for folder in [dir.to_path_buf(), dir.join("backups")] {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(!name.contains("tmp"), "{name}");
        }
    }
}

#[test]
fn a_live_file_held_by_another_handle_is_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let vault = two_saves(dir.path());
    let before = fs::read(live(dir.path())).unwrap();
    // Nothing shared, as a scanner or a sync client may open it.
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(live(dir.path()))
        .unwrap();

    assert!(vault.save(&accounts(1, "third"), &KEY).is_err());
    drop(held);

    assert_eq!(fs::read(live(dir.path())).unwrap(), before);
    assert_eq!(vault.backups().unwrap().len(), 1);
    assert_no_temps(dir.path());
}

#[test]
fn a_read_only_live_file_is_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let vault = two_saves(dir.path());
    let before = fs::read(live(dir.path())).unwrap();
    let mut permissions = fs::metadata(live(dir.path())).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(live(dir.path()), permissions.clone()).unwrap();

    let result = vault.save(&accounts(1, "third"), &KEY);

    let after = fs::read(live(dir.path())).unwrap();
    #[expect(clippy::permissions_set_readonly_false, reason = "Windows only")]
    permissions.set_readonly(false);
    fs::set_permissions(live(dir.path()), permissions).unwrap();
    assert!(result.is_err());
    assert_eq!(after, before);
    assert_no_temps(dir.path());
}

#[test]
fn nothing_changes_when_a_backup_cannot_be_written() {
    let dir = tempfile::tempdir().unwrap();
    let vault = FileVault::new(dir.path().to_path_buf());
    vault.save(&accounts(1, "old"), &KEY).unwrap();
    let before = fs::read(live(dir.path())).unwrap();
    fs::write(dir.path().join("backups"), b"in the way").unwrap();

    assert!(vault.save(&accounts(1, "new"), &KEY).is_err());

    assert_eq!(fs::read(live(dir.path())).unwrap(), before);
    assert_no_temps(dir.path());
}

#[test]
fn a_damaged_newest_backup_does_not_hide_the_older_ones() {
    let dir = tempfile::tempdir().unwrap();
    let vault = two_saves(dir.path());
    vault.save(&accounts(1, "third"), &KEY).unwrap();
    let backups = vault.backups().unwrap();
    let folder = dir.path().join("backups");
    fs::write(folder.join(&backups[0].name), b"").unwrap();

    let damaged = vault.open_backup(&backups[0].name, &KEY);
    assert!(matches!(damaged, Err(VaultError::Corrupt(_))));
    let older = vault.open_backup(&backups[1].name, &KEY).unwrap();
    assert_eq!(first_name(&older), "old_0");
    assert_eq!(first_name(&vault.open(&KEY).unwrap()), "third_0");
}

#[test]
fn saving_over_a_damaged_live_file_keeps_it_and_the_good_backups() {
    let dir = tempfile::tempdir().unwrap();
    let vault = two_saves(dir.path());
    let good = vault.backups().unwrap().remove(0).name;
    let mut damaged = fs::read(live(dir.path())).unwrap();
    damaged.truncate(damaged.len() / 2);
    fs::write(live(dir.path()), &damaged).unwrap();

    vault.save(&accounts(1, "third"), &KEY).unwrap();

    assert_eq!(first_name(&vault.open(&KEY).unwrap()), "third_0");
    let newest = vault.backups().unwrap().remove(0).name;
    let set_aside = fs::read(dir.path().join("backups").join(newest));
    assert_eq!(set_aside.unwrap(), damaged);
    let kept = vault.open_backup(&good, &KEY).unwrap();
    assert_eq!(first_name(&kept), "old_0");
}

#[test]
fn an_empty_live_file_counts_as_present_and_is_reported_as_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let vault = two_saves(dir.path());
    fs::write(live(dir.path()), b"").unwrap();

    assert!(vault.exists());
    let needs = vault.needs_password();
    assert!(matches!(needs, Err(VaultError::Corrupt(_))), "{needs:?}");
    assert!(matches!(vault.open(&KEY), Err(VaultError::Corrupt(_))));
}

#[test]
fn a_thousand_accounts_survive_a_save_and_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let vault = FileVault::new(dir.path().to_path_buf());
    vault.save(&accounts(1000, "many"), &KEY).unwrap();
    vault.save(&accounts(999, "many"), &KEY).unwrap();

    assert_eq!(vault.open(&KEY).unwrap().accounts.len(), 999);
    let newest = vault.backups().unwrap().remove(0).name;
    let before = vault.open_backup(&newest, &KEY).unwrap();
    let last = &before.accounts[999];
    assert_eq!(last.account.username, "many_999");
    assert_eq!(
        last.cookie.as_ref().unwrap().expose(),
        "FAKE-COOKIE-many-999"
    );
}

#[test]
fn saves_from_many_threads_leave_one_complete_version() {
    let dir = tempfile::tempdir().unwrap();
    let vault = FileVault::new(dir.path().to_path_buf());
    std::thread::scope(|scope| {
        for writer in 0..8 {
            let vault = &vault;
            scope.spawn(move || {
                let data = accounts(20, &format!("w{writer}"));
                vault.save(&data, &KEY).unwrap();
            });
        }
    });

    assert_eq!(vault.open(&KEY).unwrap().accounts.len(), 20);
    let backups = vault.backups().unwrap();
    assert_eq!(backups.len(), 7);
    for backup in backups {
        let data = vault.open_backup(&backup.name, &KEY).unwrap();
        assert_eq!(data.accounts.len(), 20);
    }
    assert_no_temps(dir.path());
}

/// Imports `bytes` and checks that the file is byte-identical afterwards.
fn import(name: &str, bytes: &[u8]) -> Result<usize, VaultError> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AccountData.json");
    fs::write(&path, bytes).unwrap();
    let result = LegacyFiles::new().preview(&path, None);
    assert_eq!(fs::read(&path).unwrap(), bytes, "{name} changed the source");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "{name}");
    result.map(|preview| preview.data.accounts.len())
}

#[test]
fn hostile_account_files_are_refused_or_skipped_and_never_touched() {
    let deep = format!("{}{}", "[".repeat(200_000), "]".repeat(200_000));
    let nested = format!(
        r#"[{{"Username":"FakeUser","Fields":{{"a":{}{}}}}}]"#,
        "[".repeat(200_000),
        "]".repeat(200_000)
    );
    let utf16: Vec<u8> =
        r#"[{"Username":"FakeUser"}]"#.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let many = format!("[{}0]", "0,".repeat(100_000));
    let wide = format!(
        r#"[{{"Username":"FakeUser","Description":"{}"}}]"#,
        "x".repeat(8 * 1024 * 1024)
    );
    let cases: &[(&str, &[u8], Option<usize>)] = &[
        ("empty", b"", Some(0)),
        ("garbage", b"\x00\x01\x02garbage", None),
        ("truncated", br#"[{"Username":"FakeUser","Secur"#, None),
        ("an object", br#"{"Username":"FakeUser"}"#, None),
        ("latin-1", b"[{\"Username\":\"Fake\xe9\"}]", None),
        ("utf-16", &utf16, None),
        ("deep", deep.as_bytes(), Some(0)),
        ("nested field", nested.as_bytes(), Some(1)),
        (
            "lone surrogate",
            br#"[{"Username":"FakeUser","Alias":"\ud800"}]"#,
            Some(1),
        ),
        ("many", many.as_bytes(), Some(0)),
        ("wide", wide.as_bytes(), Some(1)),
    ];
    for (name, bytes, expected) in cases {
        let found = import(name, bytes).ok();
        assert_eq!(found, *expected, "{name}");
    }
}
