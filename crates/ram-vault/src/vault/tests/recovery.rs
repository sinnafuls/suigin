//! A missing or damaged file, getting back from it, and changing the key.

use super::*;

/// Name and bytes of every backup, newest first.
fn backup_files(vault: &FileVault) -> Vec<(String, Vec<u8>)> {
    let folder = vault.dir.join(BACKUPS);
    let names = vault.backup_names().unwrap().into_iter();
    names
        .map(|(name, _)| (name.clone(), fs::read(folder.join(name)).unwrap()))
        .collect()
}

fn found(dir: &Path, prefix: &str) -> PathBuf {
    let mut entries = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    entries
        .find(|p| p.file_name().unwrap().to_str().unwrap().starts_with(prefix))
        .unwrap()
}

#[test]
fn a_missing_live_file_beside_backups_is_damage_and_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("one"), &key).unwrap();
    vault.save(&sample("two"), &key).unwrap();
    fs::remove_file(dir.path().join(LIVE)).unwrap();
    let before = backup_files(&vault);

    assert!(vault.exists());
    assert!(matches!(
        vault.needs_password(),
        Err(VaultError::Corrupt(_))
    ));
    assert!(matches!(vault.open(&key), Err(VaultError::Corrupt(_))));
    for _ in 0..11 {
        let empty = vault.save(&VaultData::default(), &key);
        assert!(matches!(empty, Err(VaultError::Corrupt(_))));
    }
    assert!(!dir.path().join(LIVE).exists());
    assert_eq!(backup_files(&vault), before);
}

#[test]
fn setting_aside_gives_a_first_run_that_cannot_rotate_the_old_backups() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("one"), &key).unwrap();
    vault.save(&sample("two"), &key).unwrap();
    let live = fs::read(dir.path().join(LIVE)).unwrap();
    let before = backup_files(&vault);

    vault.set_aside().unwrap();
    assert!(!vault.exists());
    for _ in 0..12 {
        vault.save(&VaultData::default(), &key).unwrap();
    }
    assert_eq!(fs::read(found(dir.path(), SET_ASIDE_PREFIX)).unwrap(), live);
    let kept = found(dir.path(), "backups-set-aside-");
    assert_eq!(fs::read(kept.join(&before[0].0)).unwrap(), before[0].1);
}

#[test]
fn recovering_keeps_the_damaged_file_and_every_backup() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = password("FAKE-PASS");
    for round in 0..11 {
        vault.save(&sample(&round.to_string()), &key).unwrap();
    }
    fs::write(dir.path().join(LIVE), b"FAKE damage").unwrap();
    let before = backup_files(&vault);
    assert_eq!(before.len(), KEPT_BACKUPS);
    let oldest = &before[9].0;

    let wrong = vault.recover(oldest, &password("FAKE-OTHER"));
    assert!(matches!(wrong, Err(VaultError::Decrypt)));
    assert_eq!(fs::read(dir.path().join(LIVE)).unwrap(), b"FAKE damage");

    vault.recover(oldest, &key).unwrap();
    assert_eq!(username(&vault.open(&key).unwrap()), "0");
    let aside = found(dir.path(), SET_ASIDE_PREFIX);
    assert_eq!(fs::read(aside).unwrap(), b"FAKE damage");
    assert_eq!(backup_files(&vault), before);
}

#[test]
fn a_new_key_reseals_the_backups_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let (windows, old, new) = (
        VaultKey::WindowsUser,
        password("FAKE-OLD"),
        password("FAKE-NEW"),
    );
    vault.save(&sample("0"), &windows).unwrap();
    vault.save(&sample("1"), &password("FAKE-LOST")).unwrap();
    vault.save(&sample("2"), &old).unwrap();
    vault.save(&sample("3"), &old).unwrap();
    vault.save(&sample("4"), &new).unwrap();
    let before = backup_files(&vault);

    let kept = vault.reseal_backups(&old, &new).unwrap();

    // Newest first: "3", "2", "1" (another password), "0".
    assert_eq!(kept, [before[2].0.clone()]);
    let after = backup_files(&vault);
    assert_eq!(after[2], before[2]);
    for (at, tag) in [(0, "3"), (1, "2"), (3, "0")] {
        assert_eq!(after[at].0, before[at].0);
        let name = &after[at].0;
        assert_eq!(username(&vault.open_backup(name, &new).unwrap()), tag);
        assert!(vault.open_backup(name, &old).is_err());
    }
}

#[test]
fn a_backup_that_cannot_be_replaced_stays_readable() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let (old, new) = (password("FAKE-OLD"), password("FAKE-NEW"));
    vault.save(&sample("0"), &old).unwrap();
    vault.save(&sample("1"), &old).unwrap();
    let before = backup_files(&vault);
    // FILE_SHARE_READ only: it can be read but not replaced.
    let hold = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.path().join(BACKUPS).join(&before[0].0))
        .unwrap();

    let kept = vault.reseal_backups(&old, &new).unwrap();
    drop(hold);

    assert_eq!(kept, [before[0].0.clone()]);
    assert_eq!(backup_files(&vault), before);
    let files = fs::read_dir(dir.path().join(BACKUPS)).unwrap().count();
    assert_eq!(files, 1);
}

#[test]
fn damage_is_not_called_a_wrong_password_or_user() {
    for key in keys() {
        let dir = tempfile::tempdir().unwrap();
        let vault = vault(dir.path());
        vault.save(&sample("one"), &key).unwrap();
        let path = dir.path().join(LIVE);
        let good = fs::read(&path).unwrap();
        let mut flipped = good.clone();
        // Inside the DPAPI blob, or the salt.
        flipped[30] ^= 1;
        for bad in [&flipped[..], &good[..good.len() - 100]] {
            fs::write(&path, bad).unwrap();
            assert!(matches!(vault.open(&key), Err(VaultError::Corrupt(_))));
        }
    }
}

/// Written by the first format, before the checksum.
#[test]
fn a_version_1_file_still_opens_and_is_upgraded_on_save() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let path = dir.path().join(LIVE);
    fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/v1-password.ram"),
    )
    .unwrap();
    let key = password("FAKE-PASS");
    let data = vault.open(&key).unwrap();
    assert_eq!(username(&data), "v1");
    vault.save(&data, &key).unwrap();
    assert_eq!(fs::read(&path).unwrap()[8], 2);
}

#[test]
fn an_interrupted_reseal_can_be_run_again() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let (old, new) = (password("FAKE-OLD"), password("FAKE-NEW"));
    vault.save(&sample("0"), &old).unwrap();
    vault.save(&sample("1"), &old).unwrap();
    let name = backup_files(&vault)[0].0.clone();
    let left = dir.path().join(BACKUPS).join(format!("{name}.tmp"));
    fs::write(&left, b"FAKE half").unwrap();
    assert_eq!(backup_files(&vault).len(), 1);

    assert!(vault.reseal_backups(&old, &new).unwrap().is_empty());
    assert_eq!(username(&vault.open_backup(&name, &new).unwrap()), "0");
    assert!(!left.exists());
}

#[test]
fn recovering_sets_aside_a_live_file_that_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("one"), &key).unwrap();
    vault.save(&sample("two"), &key).unwrap();
    let before = backup_files(&vault);
    // Windows refuses to open a folder as a file.
    fs::remove_file(dir.path().join(LIVE)).unwrap();
    fs::create_dir(dir.path().join(LIVE)).unwrap();
    assert!(matches!(vault.open(&key), Err(VaultError::Io(_))));

    vault.recover(&before[0].0, &key).unwrap();
    assert_eq!(username(&vault.open(&key).unwrap()), "one");
    assert!(found(dir.path(), SET_ASIDE_PREFIX).is_dir());
    assert_eq!(backup_files(&vault), before);
}
