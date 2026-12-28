//! Saving the progress of a timed switch.

use super::*;

#[test]
fn saving_progress_replaces_the_file_and_takes_no_backup() {
    let dir = tempfile::tempdir().unwrap();
    let vault = vault(dir.path());
    let key = VaultKey::WindowsUser;
    vault.save(&sample("first"), &key).unwrap();
    vault.save(&sample("second"), &key).unwrap();
    let before = vault.backups().unwrap();

    let third = sample("third");
    vault.save_progress(&third, &key).unwrap();

    assert_eq!(plain(&vault.open(&key).unwrap()), plain(&third));
    let names = |backups: &[Backup]| backups.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&vault.backups().unwrap()), names(&before));
}
