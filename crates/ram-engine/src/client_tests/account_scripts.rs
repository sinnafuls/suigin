//! Scripts of the library, and the guarded files written for their accounts.

use std::path::PathBuf;

use ram_core::WatchError;
use ram_core::scripts::{
    AccountScript, HostControl, account_file_name, account_script_text, guarded_user,
};

use super::*;

struct NoHosts;

impl HostControl for NoHosts {
    fn running(&self, _: &Path) -> Result<bool, WatchError> {
        Ok(false)
    }
    fn start(&self, _: &Path) -> Result<(), WatchError> {
        panic!("nothing asked to start a host")
    }
    fn stop(&self, _: &Path) -> Result<(), WatchError> {
        panic!("nothing asked to stop a host")
    }
}

/// A rig with one approved host folder.
async fn hosted() -> (Rig, tempfile::TempDir) {
    let rig = Rig::new(false).await;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("autoexec")).unwrap();
    let engine = &rig.engine;
    engine.scripts_with(PathBuf::new(), Arc::new(NoHosts));
    let host = engine
        .check_host(root.path().to_owned(), None)
        .await
        .unwrap();
    engine.approve_host(host).await.unwrap();
    (rig, root)
}

fn script(name: &str, body: &str, accounts: Vec<AccountId>) -> AccountScript {
    AccountScript {
        id: uuid::Uuid::new_v4(),
        name: name.to_owned(),
        body: body.to_owned(),
        accounts,
    }
}

async fn per_account(rig: &Rig, on: bool) {
    let mut settings = rig.engine.settings().unwrap();
    settings.scripts.per_account = on;
    settings.scripts.per_account_accepted = on;
    rig.engine.set_settings(settings).await.unwrap();
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_guard_runs_only_for_its_user() {
    let text = account_script_text(UserId(12345), "Farm\nscript", "print('hi')");
    assert!(text.contains("tostring(me.UserId) ~= \"12345\""), "{text}");
    assert!(text.contains("-- Farm script\n"), "{text}");
    assert!(text.ends_with("\nprint('hi')"), "{text}");
    assert_eq!(guarded_user(&text), Some(UserId(12345)));
    assert_eq!(guarded_user("print(1)"), None);
    // A body with a byte order mark does not put one in the middle of the file.
    let text = account_script_text(UserId(1), "x", "\u{feff}print(2)");
    assert_eq!(text.matches('\u{feff}').count(), 0);
}

#[tokio::test]
async fn nothing_is_written_until_the_setting_is_on() {
    let (rig, root) = hosted().await;
    let script = script("Farm", "print('one')", vec![rig.first]);
    rig.engine.save_script(script.clone()).await.unwrap();
    let folder = root.path().join("autoexec");
    assert!(names(&folder).is_empty(), "{:?}", names(&folder));

    per_account(&rig, true).await;
    assert_eq!(names(&folder), [account_file_name(rig.first, script.id)]);
    let text =
        std::fs::read_to_string(folder.join(account_file_name(rig.first, script.id))).unwrap();
    assert!(text.contains("UserId) ~= \"1\""), "{text}");
    assert!(text.ends_with("print('one')"), "{text}");
}

#[tokio::test]
async fn only_the_assigned_accounts_get_a_file_and_dropping_removes_it() {
    let (rig, root) = hosted().await;
    per_account(&rig, true).await;
    let script = script("Farm", "print('one')", vec![rig.first]);
    let saved = rig.engine.save_script(script).await.unwrap();
    let folder = root.path().join("autoexec");
    assert_eq!(names(&folder), [account_file_name(rig.first, saved.id)]);

    rig.engine
        .set_script_accounts(saved.id, &[rig.second])
        .await
        .unwrap();
    assert_eq!(names(&folder), [account_file_name(rig.second, saved.id)]);
    let text =
        std::fs::read_to_string(folder.join(account_file_name(rig.second, saved.id))).unwrap();
    assert!(text.contains("UserId) ~= \"2\""), "{text}");

    rig.engine.set_script_accounts(saved.id, &[]).await.unwrap();
    assert!(names(&folder).is_empty());
}

#[tokio::test]
async fn changing_the_body_rewrites_the_file_and_rename_keeps_the_file() {
    let (rig, root) = hosted().await;
    per_account(&rig, true).await;
    let mut saved = rig
        .engine
        .save_script(script("Farm", "print('one')", vec![rig.first]))
        .await
        .unwrap();
    saved.body = "print('two')".to_owned();
    saved.name = "Mine".to_owned();
    let saved = rig.engine.save_script(saved).await.unwrap();
    let folder = root.path().join("autoexec");
    assert_eq!(names(&folder), [account_file_name(rig.first, saved.id)]);
    let text =
        std::fs::read_to_string(folder.join(account_file_name(rig.first, saved.id))).unwrap();
    assert!(
        text.contains("print('two')") && text.contains("-- Mine\n"),
        "{text}"
    );
}

#[tokio::test]
async fn turning_the_setting_off_or_deleting_removes_the_files() {
    let (rig, root) = hosted().await;
    per_account(&rig, true).await;
    let saved = rig
        .engine
        .save_script(script("Farm", "print('one')", vec![rig.first, rig.second]))
        .await
        .unwrap();
    let folder = root.path().join("autoexec");
    assert_eq!(names(&folder).len(), 2);
    // Someone else's file there stays.
    std::fs::write(folder.join("mine.lua"), "kept").unwrap();

    per_account(&rig, false).await;
    assert_eq!(names(&folder), ["mine.lua"]);

    per_account(&rig, true).await;
    assert_eq!(names(&folder).len(), 3);
    rig.engine.delete_script(saved.id).await.unwrap();
    assert_eq!(names(&folder), ["mine.lua"]);
    assert!(rig.engine.script_library().unwrap().is_empty());
}

#[tokio::test]
async fn removing_an_account_takes_its_files_with_it() {
    let (rig, root) = hosted().await;
    per_account(&rig, true).await;
    rig.engine
        .save_script(script("Farm", "print('one')", vec![rig.first, rig.second]))
        .await
        .unwrap();
    let folder = root.path().join("autoexec");
    assert_eq!(names(&folder).len(), 2);
    rig.engine.remove_accounts(&[rig.first]).await.unwrap();
    assert_eq!(names(&folder).len(), 1);
    let kept = rig.engine.script_library().unwrap();
    assert_eq!(kept[0].accounts, [rig.second]);
}

#[tokio::test]
async fn removing_the_host_takes_them_too_and_a_draft_cannot_restore_the_library() {
    let (rig, root) = hosted().await;
    per_account(&rig, true).await;
    let saved = rig
        .engine
        .save_script(script("Farm", "print('one')", vec![rig.first]))
        .await
        .unwrap();
    let folder = root.path().join("autoexec");
    assert_eq!(names(&folder).len(), 1);

    // A stale settings draft neither drops nor adds a script.
    let mut stale = rig.engine.settings().unwrap();
    stale.scripts.library.clear();
    stale
        .scripts
        .library
        .push(script("Ghost", "print('x')", vec![rig.first]));
    rig.engine.set_settings(stale).await.unwrap();
    let kept = rig.engine.script_library().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].id, saved.id);

    rig.engine.remove_host(root.path()).await.unwrap();
    assert_eq!(names(&folder), Vec::<String>::new());
}

#[tokio::test]
async fn names_and_sizes_are_checked() {
    let (rig, _root) = hosted().await;
    let engine = &rig.engine;
    let bad = |name: &str| script(name, "print(1)", vec![]);
    for name in ["", "   ", &"x".repeat(61), "a\nb"] {
        assert!(engine.save_script(bad(name)).await.is_err(), "{name:?}");
    }
    assert!(engine.save_script(bad("Farm")).await.is_ok());
    assert!(
        engine.save_script(bad("farm")).await.is_err(),
        "same name twice"
    );
    let large = script("Big", &"x".repeat(64 * 1024 + 1), vec![]);
    assert!(engine.save_script(large).await.is_err());
    let ok = script("Just right", &"x".repeat(64 * 1024), vec![]);
    assert!(engine.save_script(ok).await.is_ok());
    // Accounts that do not exist are left out.
    let unknown = script("Ghost", "print(1)", vec![AccountId::random()]);
    let saved = engine.save_script(unknown).await.unwrap();
    assert!(saved.accounts.is_empty());
    // An edit that comes with the same id keeps the account list it was given.
    let mut edited = saved.clone();
    edited.accounts = vec![rig.first];
    edited.body = "print(2)".to_owned();
    let edited = engine.save_script(edited).await.unwrap();
    assert_eq!(edited.accounts, [rig.first]);
    assert_eq!(engine.script_library().unwrap().len(), 3);
}
