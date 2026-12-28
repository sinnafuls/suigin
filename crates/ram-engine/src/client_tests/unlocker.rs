//! The FPS unlocker of another maker, against fake processes. Nothing is run.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::Unlocker;

fn after(seconds: u64) -> OffsetDateTime {
    NOW + time::Duration::seconds(seconds as i64)
}

/// A folder holding a fake `unlocker.exe` and a script.
fn folder() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    for name in ["unlocker.exe", "unlocker.bat"] {
        std::fs::write(folder.path().join(name), b"fake").unwrap();
    }
    folder
}

async fn set(rig: &Rig, accepted: bool, folder: &Path, program: &str) {
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.scan_interval = Duration::from_secs(600);
    settings.unlocker.enabled = true;
    settings.unlocker.notice_accepted = accepted;
    settings.unlocker.folder = Some(folder.to_owned());
    settings.unlocker.program = program.to_owned();
    rig.engine.set_settings(settings).await.unwrap();
}

fn started(rig: &Rig) -> Vec<PathBuf> {
    rig.processes.programs.lock().unwrap().clone()
}

fn said(rig: &mut Rig) -> usize {
    let notices = rig.notices();
    notices.iter().filter(|m| m.contains("unlocker")).count()
}

#[tokio::test]
async fn nothing_is_started_while_off_or_without_a_client() {
    let folder = folder();
    let mut rig = Rig::new(true).await;
    set(&rig, false, folder.path(), "unlocker.exe").await;
    rig.launch(rig.first).await;
    rig.engine.scan(after(0)).await.unwrap();
    assert!(started(&rig).is_empty());
    assert_eq!(rig.engine.unlocker(), None);

    let rig = Rig::new(true).await;
    set(&rig, true, folder.path(), "unlocker.exe").await;
    rig.engine.scan(after(0)).await.unwrap();
    assert!(started(&rig).is_empty());
}

#[tokio::test]
async fn it_is_started_once_and_again_only_after_all_clients_were_closed() {
    let folder = folder();
    let mut rig = Rig::new(true).await;
    set(&rig, true, folder.path(), "unlocker.exe").await;
    let client = rig.launch(rig.first).await;
    rig.engine.scan(after(0)).await.unwrap();
    rig.engine.scan(after(60)).await.unwrap();
    assert_eq!(started(&rig), [folder.path().join("unlocker.exe")]);
    assert_eq!(rig.engine.unlocker(), Some(Unlocker::Running));

    // The user closes it: it stays closed.
    rig.processes.programs.lock().unwrap().clear();
    rig.engine.scan(after(120)).await.unwrap();
    assert!(started(&rig).is_empty());
    assert_eq!(rig.engine.unlocker(), Some(Unlocker::Stopped));

    rig.kill(client);
    rig.engine.scan(after(180)).await.unwrap();
    rig.launch(rig.first).await;
    rig.engine.scan(after(181)).await.unwrap();
    assert_eq!(started(&rig).len(), 1);
}

#[tokio::test]
async fn it_is_not_looked_for_again_within_thirty_seconds() {
    let folder = folder();
    let mut rig = Rig::new(true).await;
    set(&rig, true, folder.path(), "unlocker.exe").await;
    rig.launch(rig.first).await;
    rig.engine.scan(after(0)).await.unwrap();
    rig.processes.programs.lock().unwrap().clear();
    rig.engine.scan(after(29)).await.unwrap();
    assert_eq!(rig.engine.unlocker(), Some(Unlocker::Running));
    rig.engine.scan(after(30)).await.unwrap();
    assert_eq!(rig.engine.unlocker(), Some(Unlocker::Stopped));
}

#[tokio::test]
async fn only_an_exe_right_inside_a_local_folder_is_started() {
    let folder = folder();
    std::fs::create_dir(folder.path().join("sub")).unwrap();
    std::fs::write(folder.path().join("sub").join("deep.exe"), b"fake").unwrap();
    let whole = folder.path().join("unlocker.exe").display().to_string();
    let cases = [
        (folder.path().join("gone"), "unlocker.exe"),
        (folder.path().to_owned(), "gone.exe"),
        (folder.path().to_owned(), "unlocker.bat"),
        (folder.path().to_owned(), r"sub\deep.exe"),
        (folder.path().join("sub"), r"..\unlocker.exe"),
        (folder.path().to_owned(), whole.as_str()),
        (folder.path().to_owned(), ""),
        (PathBuf::from(r"\\server\share"), "unlocker.exe"),
        (PathBuf::from("relative"), "unlocker.exe"),
    ];
    for (at, program) in cases {
        let mut rig = Rig::new(true).await;
        set(&rig, true, &at, program).await;
        rig.launch(rig.first).await;
        rig.engine.scan(after(0)).await.unwrap();
        rig.engine.scan(after(60)).await.unwrap();
        assert!(started(&rig).is_empty(), "{at:?} {program}");
        assert_eq!(rig.engine.unlocker(), Some(Unlocker::Missing), "{program}");
        assert_eq!(said(&mut rig), 1, "{at:?} {program}");
    }
}

#[tokio::test]
async fn a_failure_to_start_is_said_once_and_not_tried_again() {
    let folder = folder();
    let mut rig = Rig::new(true).await;
    set(&rig, true, folder.path(), "unlocker.exe").await;
    *rig.processes.start_fails.lock().unwrap() = true;
    rig.launch(rig.first).await;
    rig.engine.scan(after(0)).await.unwrap();
    assert_eq!(rig.engine.unlocker(), Some(Unlocker::Failed));
    *rig.processes.start_fails.lock().unwrap() = false;
    rig.engine.scan(after(60)).await.unwrap();
    assert!(started(&rig).is_empty());
    assert_eq!(said(&mut rig), 1);
    assert!(rig.processes.closed.lock().unwrap().is_empty());
}
