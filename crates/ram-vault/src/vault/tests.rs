use std::os::windows::fs::OpenOptionsExt;
use std::process::{Command, Stdio};
use std::time::Instant;

use proptest::prelude::*;
use ram_core::settings::{FavouriteGame, RecentGame, Session, SessionEntry};
use ram_core::{Account, AccountRecord, JoinTarget, PlaceId, PrivateCode};
use sha2::Digest;

use super::*;

mod progress;
mod recovery;

fn vault(dir: &Path) -> FileVault {
    FileVault {
        kdf: KdfParams {
            m_kib: 8,
            t: 1,
            p: 1,
        },
        ..FileVault::new(dir.to_path_buf())
    }
}

fn password(text: &str) -> VaultKey {
    VaultKey::Password(text.into())
}

fn keys() -> [VaultKey; 2] {
    [VaultKey::WindowsUser, password("FAKE-PASS")]
}

fn sample(tag: &str) -> VaultData {
    let target = JoinTarget::PrivateServer {
        place: PlaceId(1818),
        link_code: PrivateCode("FAKE-LINK".into()),
        access_code: None,
    };
    let account = Account {
        username: tag.to_owned(),
        saved_target: Some(target.clone()),
        last_used: Some(OffsetDateTime::UNIX_EPOCH),
        ..Account::default()
    };
    let mut data = VaultData {
        sessions: vec![Session {
            id: uuid::Uuid::new_v4(),
            name: "evening".into(),
            entries: vec![SessionEntry {
                account: account.id,
                target: target.clone(),
                window: None,
                server: None,
            }],
            hotkey: None,
            pool: None,
            mode: Default::default(),
            rotation: Default::default(),
        }],
        favourites: vec![FavouriteGame {
            name: "fav".into(),
            target,
        }],
        recent: vec![RecentGame {
            place: PlaceId(1),
            name: "recent".into(),
            played_at: None,
        }],
        accounts: vec![AccountRecord {
            account,
            cookie: Some(format!("FAKE-COOKIE-{tag}").into()),
            password: Some("FAKE-PASSWORD".into()),
        }],
        ..VaultData::default()
    };
    data.settings.general.hide_usernames = true;
    data.secrets.api_token = Some("FAKE-TOKEN".into());
    data.secrets.discord_webhook = Some("FAKE-HOOK".into());
    data
}

/// Everything, secrets included.
fn plain(data: &VaultData) -> Vec<u8> {
    disk::encode(data).unwrap().to_vec()
}

fn username(data: &VaultData) -> &str {
    &data.accounts[0].account.username
}

#[test]
fn round_trips_for_both_key_types() {
    for key in keys() {
        let dir = tempfile::tempdir().unwrap();
        let vault = vault(dir.path());
        assert!(!vault.exists());
        let data = sample("one");
        vault.save(&data, &key).unwrap();
        assert!(vault.exists());
        assert_eq!(plain(&vault.open(&key).unwrap()), plain(&data));
        assert_eq!(
            vault.needs_password().unwrap(),
            matches!(key, VaultKey::Password(_))
        );
        let file = fs::read(dir.path().join(LIVE)).unwrap();
        assert!(!file.windows(4).any(|w| w == b"FAKE"));
        assert!(!format!("{:?}", vault.open(&key).unwrap()).contains("FAKE-"));
    }
}

#[test]
fn every_save_uses_a_fresh_nonce() {
    for key in keys() {
        let dir = tempfile::tempdir().unwrap();
        let vault = vault(dir.path());
        let data = sample("same");
        let nonce = || {
            vault.save(&data, &key).unwrap();
            let file = fs::read(dir.path().join(LIVE)).unwrap();
            let body = disk::encode(&data).unwrap().len() + 16;
            let end = file.len() - 32;
            file[end - body - 24..end - body].to_vec()
        };
        assert_ne!(nonce(), nonce());
    }
}

#[test]
fn the_default_password_cost_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let vault = FileVault::new(dir.path().to_path_buf());
    let key = password("FAKE-PASS");
    vault.save(&sample("one"), &key).unwrap();
    assert_eq!(username(&vault.open(&key).unwrap()), "one");
}

#[test]
fn wrong_or_missing_password() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    vault.save(&sample("one"), &password("FAKE-PASS")).unwrap();
    let wrong = vault.open(&password("FAKE-OTHER")).unwrap_err();
    assert!(matches!(wrong, VaultError::Decrypt));
    assert!(!format!("{wrong:?} {wrong}").contains("FAKE"));
    assert!(matches!(
        vault.open(&VaultKey::WindowsUser),
        Err(VaultError::PasswordRequired)
    ));
}

#[test]
fn an_empty_account_list_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("one"), &key).unwrap();
    vault.save(&VaultData::default(), &key).unwrap();
    assert!(vault.open(&key).unwrap().accounts.is_empty());
}

#[test]
fn any_changed_or_missing_byte_is_an_error() {
    for key in keys() {
        let dir = tempfile::tempdir().unwrap();
        let vault = vault(dir.path());
        vault.save(&sample("one"), &key).unwrap();
        let path = dir.path().join(LIVE);
        let good = fs::read(&path).unwrap();
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            fs::write(&path, &bad).unwrap();
            let error = vault.open(&key).expect_err(&format!("byte {at}"));
            assert!(!format!("{error:?} {error}").contains("FAKE"));
            fs::write(&path, &good[..at]).unwrap();
            assert!(vault.open(&key).is_err(), "length {at}");
            let _ = vault.needs_password();
        }
    }
}

#[test]
fn hostile_key_settings_are_refused_before_any_work() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = password("FAKE-PASS");
    vault.save(&sample("one"), &key).unwrap();
    let path = dir.path().join(LIVE);
    let good = fs::read(&path).unwrap();
    // magic 8, version 2, source 1, salt 16, then m, t, p.
    for offset in [27, 31, 35] {
        let mut bad = good.clone();
        bad[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        // A hostile file can carry a checksum that matches.
        let end = bad.len() - 32;
        let sum = sha2::Sha256::digest(&bad[..end]);
        bad[end..].copy_from_slice(&sum);
        fs::write(&path, &bad).unwrap();
        assert!(matches!(
            vault.open(&key),
            Err(VaultError::Corrupt("key settings out of range"))
        ));
    }
}

#[test]
fn a_newer_file_is_neither_read_nor_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("one"), &key).unwrap();
    let path = dir.path().join(LIVE);
    let mut newer = fs::read(&path).unwrap();
    newer[8] = 3;
    fs::write(&path, &newer).unwrap();
    for result in [vault.open(&key).map(drop), vault.save(&sample("two"), &key)] {
        assert!(matches!(result, Err(VaultError::TooNew { found: 3 })));
    }
    assert_eq!(fs::read(&path).unwrap(), newer);
}

#[test]
fn keeps_ten_backups_and_restores_an_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = password("FAKE-PASS");
    for round in 0..15 {
        vault.save(&sample(&round.to_string()), &key).unwrap();
    }
    let backups = vault.backups().unwrap();
    assert_eq!(backups.len(), KEPT_BACKUPS);
    assert!(backups.windows(2).all(|w| w[0].taken_at > w[1].taken_at));
    let newest = vault.open_backup(&backups[0].name, &key).unwrap();
    assert_eq!(username(&newest), "13");
    let oldest = vault.open_backup(&backups[9].name, &key).unwrap();
    assert_eq!(username(&oldest), "4");
    assert_eq!(username(&vault.open(&key).unwrap()), "14");

    vault.save(&oldest, &key).unwrap();
    assert_eq!(username(&vault.open(&key).unwrap()), "4");
    assert_eq!(vault.backups().unwrap().len(), KEPT_BACKUPS);
}

#[test]
fn a_pinned_backup_outlasts_later_saves_and_removals() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = password("FAKE-PASS");
    let pin = |tag: &str| {
        vault.save(&sample(tag), &key).unwrap();
        vault.save(&sample(tag), &key).unwrap();
        let newest = vault.backups().unwrap().remove(0);
        vault.pin_backup(&newest.name).unwrap();
    };
    let pinned = || {
        let all = vault.backups().unwrap().into_iter();
        let all = all.filter(|b| b.name.starts_with(PINNED_PREFIX));
        all.map(|b| username(&vault.open_backup(&b.name, &key).unwrap()).to_owned())
            .collect::<Vec<_>>()
    };
    pin("first");
    pin("second");
    for round in 0..25 {
        vault.save(&sample(&round.to_string()), &key).unwrap();
    }
    assert_eq!(pinned(), ["second", "first"]);
    assert_eq!(vault.backups().unwrap().len(), KEPT_BACKUPS + 2);

    // Bounded: the oldest goes once there are more than are kept.
    for round in 0..KEPT_PINNED - 1 {
        pin(&format!("later-{round}"));
    }
    let left = pinned();
    assert_eq!(left.len(), KEPT_PINNED);
    assert_eq!(left.last().unwrap(), "second");

    // A new password reaches them too.
    let new = password("FAKE-NEW");
    vault.save(&sample("now"), &new).unwrap();
    assert!(vault.reseal_backups(&key, &new).unwrap().is_empty());
}

#[test]
fn a_backup_from_the_future_does_not_evict_the_newest() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("a"), &key).unwrap();
    vault.save(&sample("b"), &key).unwrap();
    let folder = dir.path().join(BACKUPS);
    let old = folder.join(&vault.backups().unwrap()[0].name);
    fs::rename(old, folder.join("vault-29990101T000000.000000000Z.ram")).unwrap();
    vault.save(&sample("c"), &key).unwrap();
    let newest = &vault.backups().unwrap()[0];
    let data = vault.open_backup(&newest.name, &key).unwrap();
    assert_eq!(username(&data), "b");
}

#[test]
fn backup_names_cannot_leave_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    for name in ["../vault.ram", r"C:\x", "vault.ram", ""] {
        assert!(matches!(
            vault.open_backup(name, &VaultKey::WindowsUser),
            Err(VaultError::Corrupt(_))
        ));
    }
}

#[test]
fn a_failed_replace_leaves_everything_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("one"), &key).unwrap();
    vault.save(&sample("two"), &key).unwrap();
    let path = dir.path().join(LIVE);
    let before = fs::read(&path).unwrap();

    // Readable, but not replaceable: FILE_SHARE_READ only.
    let hold = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    assert!(matches!(
        vault.save(&sample("three"), &key),
        Err(VaultError::Io(_))
    ));
    drop(hold);

    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(vault.backups().unwrap().len(), 1);
    let temps = fs::read_dir(dir.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_str()
                .unwrap()
                .contains("tmp")
        })
        .count();
    assert_eq!(temps, 0);
}

#[test]
fn a_second_holder_gets_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let first = vault(dir.path());
    first.save(&sample("one"), &VaultKey::WindowsUser).unwrap();
    let second = vault(dir.path());
    for result in [
        second.open(&VaultKey::WindowsUser).map(drop),
        second.save(&sample("two"), &VaultKey::WindowsUser),
        second.backups().map(drop),
    ] {
        assert!(matches!(result, Err(VaultError::InUse)));
    }
    drop(first);
    assert!(second.open(&VaultKey::WindowsUser).is_ok());
}

#[test]
fn stale_temps_go_and_other_files_stay() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(BACKUPS);
    fs::create_dir_all(&folder).unwrap();
    let stale = [
        dir.path().join(format!("{TEMP_PREFIX}0123")),
        folder.join("vault-x.ram.tmp"),
    ];
    let kept = [dir.path().join("notes.tmp"), folder.join("mine.ram")];
    for path in stale.iter().chain(&kept) {
        fs::write(path, "x").unwrap();
    }
    vault(dir.path()).backups().unwrap();
    assert!(stale.iter().all(|path| !path.exists()));
    assert!(kept.iter().all(|path| path.exists()));
}

// ----------------------------------------------------------------- kill test

const CHILD_DIR: &str = "RAM_VAULT_KILL_DIR";
const CHILD_TEST: &str = "vault::tests::kill_test_child";
const ACCOUNTS: usize = 200;
const KILLS: u32 = 60;

/// A version that is obviously torn if parts of two saves were mixed.
fn version(number: u64) -> VaultData {
    let record = |index| AccountRecord {
        account: Account {
            username: format!("user{index}"),
            alias: number.to_string(),
            ..Account::default()
        },
        cookie: Some(format!("FAKE-COOKIE-{number}").into()),
        password: None,
    };
    VaultData {
        accounts: (0..ACCOUNTS).map(record).collect(),
        ..VaultData::default()
    }
}

fn complete_version(data: &VaultData) -> u64 {
    assert_eq!(data.accounts.len(), ACCOUNTS);
    let number: u64 = data.accounts[0].account.alias.parse().unwrap();
    for record in &data.accounts {
        assert_eq!(record.account.alias, number.to_string());
        assert_eq!(
            record.cookie.as_ref().unwrap().expose(),
            &format!("FAKE-COOKIE-{number}")
        );
    }
    number
}

/// The body of the child process. Does nothing in a normal test run.
#[test]
fn kill_test_child() {
    let Some(dir) = std::env::var_os(CHILD_DIR) else {
        return;
    };
    let vault = vault(Path::new(&dir));
    let key = VaultKey::WindowsUser;
    let mut number = complete_version(&vault.open(&key).unwrap());
    loop {
        number += 1;
        vault.save(&version(number), &key).unwrap();
    }
}

#[test]
fn a_killed_saver_always_leaves_one_complete_version() {
    let dir = tempfile::tempdir().unwrap();
    let key = VaultKey::WindowsUser;
    vault(dir.path()).save(&version(0), &key).unwrap();
    let mut last = 0;
    let mut advanced = 0;
    for kill in 0..KILLS {
        let before = fs::read(dir.path().join(LIVE)).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CHILD_TEST, "--nocapture"])
            .env(CHILD_DIR, dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        // Wait for the first save, then kill at a random moment after it. Some
        // rounds kill during start-up instead.
        if kill % 6 != 0 {
            let started = Instant::now();
            while fs::read(dir.path().join(LIVE)).is_ok_and(|now| now == before) {
                assert!(started.elapsed() < Duration::from_secs(30), "no save");
                assert!(child.try_wait().unwrap().is_none(), "the child died");
                thread::sleep(Duration::from_millis(1));
            }
        }
        let [random] = format::random::<1>().unwrap();
        thread::sleep(Duration::from_micros(u64::from(random) * 200));
        assert!(child.try_wait().unwrap().is_none(), "the child died");
        child.kill().unwrap();
        child.wait().unwrap();

        let survivor = vault(dir.path());
        let number = complete_version(&survivor.open(&key).unwrap());
        assert!(number >= last, "went back from {last} to {number}");
        advanced += u32::from(number > last);
        last = number;
        for backup in survivor.backups().unwrap() {
            complete_version(&survivor.open_backup(&backup.name, &key).unwrap());
        }
    }
    assert!(
        advanced >= KILLS / 2,
        "only {advanced} rounds saved anything"
    );
    println!("{KILLS} kills, {last} versions saved");
}

// --------------------------------------------------------------------- fuzzing

proptest! {
    /// Arbitrary bytes, and arbitrary bytes behind a valid magic and version so
    /// that the key source and parameters are reached.
    #[test]
    fn arbitrary_headers_are_errors(
        tail in proptest::collection::vec(any::<u8>(), 0..300),
        source in 0u8..4,
        prefixed in any::<bool>(),
    ) {
        let mut bytes = Vec::new();
        if prefixed {
            bytes.extend_from_slice(b"RAMVAULT\x01\x00");
            bytes.push(source);
        }
        bytes.extend(tail);
        // Cost parameters that pass the bounds are capped here by the test, not
        // the code: a 256 MiB derivation per case would only be slow.
        if prefixed && source == 2 && bytes.len() >= 39 {
            for (offset, limit) in [(27, 64u32), (31, 2), (35, 2)] {
                let field: [u8; 4] = bytes[offset..offset + 4].try_into().unwrap();
                let value = u32::from_le_bytes(field);
                if value <= 256 * 1024 {
                    bytes[offset..offset + 4].copy_from_slice(&(value % limit).to_le_bytes());
                }
            }
        }
        let _ = format::needs_password(&bytes);
        let _ = format::check_not_newer(&bytes);
        prop_assert!(format::open(&bytes, &password("FAKE-PASS")).is_err());
    }
}
