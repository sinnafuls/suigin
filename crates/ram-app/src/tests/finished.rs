//! Removing finished accounts by hand.

use ram_browser::BrowserHost;
use ram_core::StateKind;

use super::*;

/// A rig with its first account done and holding a browser profile.
fn done_with_a_profile() -> (Rig, AccountId, tempfile::TempDir) {
    let mut rig = Rig::new();
    let id = rig.id(0);
    let profiles = tempfile::tempdir().unwrap();
    std::fs::create_dir(profiles.path().join(id.to_string())).unwrap();
    rig.app().platform.browser = Some(BrowserHost::new(profiles.path(), None));
    let engine = Arc::clone(&rig.app().engine);
    rig.runtime.block_on(engine.set_done(&[id], true)).unwrap();
    rig.wait(|app| app.accounts[0].state.kind == StateKind::Done);
    (rig, id, profiles)
}

#[test]
fn a_failed_backup_keeps_the_account_and_its_profile() {
    let (mut rig, id, profiles) = done_with_a_profile();
    rig.vault.broken.store(true, Ordering::SeqCst);
    rig.app().remove_finished(vec![id]);
    rig.settle();
    assert!(rig.app().accounts.iter().any(|a| a.id == id));
    assert!(profiles.path().join(id.to_string()).is_dir());
}

#[test]
fn a_failed_save_after_the_removal_still_discards_the_profile() {
    let (mut rig, id, profiles) = done_with_a_profile();
    rig.vault.breaks_after_backup.store(true, Ordering::SeqCst);
    rig.app().remove_finished(vec![id]);
    let folder = profiles.path().join(id.to_string());
    rig.wait(|app| app.unsaved.is_some() && !folder.exists());
    assert!(!rig.app().accounts.iter().any(|a| a.id == id));
}
