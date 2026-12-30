use std::fs;

use super::*;

#[test]
fn a_remote_script_stays_in_its_folder_under_its_own_names() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("autoexec");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("mine.lua"), "kept").unwrap();
    for name in ["", "..", "../x", r"a\b", "a.lua", "a b", &"x".repeat(65)] {
        assert!(
            remote_script(root.path(), &folder, name, Some("print()")).is_err(),
            "{name}"
        );
    }
    let large = "x".repeat(MOST_BYTES as usize + 1);
    assert!(remote_script(root.path(), &folder, "big", Some(&large)).is_err());
    let outside = tempfile::tempdir().unwrap();
    assert!(remote_script(root.path(), outside.path(), "a", Some("print()")).is_err());

    remote_script(root.path(), &folder, "a", Some("print()")).unwrap();
    let written = folder.join("suigin-remote-a.lua");
    assert_eq!(fs::read_to_string(&written).unwrap(), "print()");
    remote_script(root.path(), &folder, "b", Some("print()")).unwrap();
    remote_script(root.path(), &folder, "b", None).unwrap();
    // Taking the approval back removes what was written, and nothing else.
    sync(root.path(), &folder, None);
    let left: Vec<_> = fs::read_dir(&folder).unwrap().flatten().collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].file_name(), "mine.lua");
}

#[test]
fn per_account_files_are_written_and_stale_ones_removed_and_nothing_else() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("autoexec");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("mine.lua"), "kept").unwrap();
    fs::write(folder.join("suigin-heartbeat.lua"), "kept").unwrap();
    fs::write(folder.join("suigin-remote-a.lua"), "kept").unwrap();
    let one = "suigin-account-a-1.lua".to_owned();
    let two = "suigin-account-b-2.lua".to_owned();
    let wanted = vec![
        (one.clone(), "print(1)".to_owned()),
        (two.clone(), "print(2)".to_owned()),
    ];
    let files = sync_accounts(root.path(), &folder, &wanted);
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|f| f.problem.is_none()), "{files:?}");
    assert_eq!(fs::read_to_string(folder.join(&one)).unwrap(), "print(1)");

    // Unchanged files are left alone.
    let written = fs::metadata(folder.join(&one)).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    sync_accounts(root.path(), &folder, &wanted);
    assert_eq!(
        fs::metadata(folder.join(&one)).unwrap().modified().unwrap(),
        written
    );

    // Dropping one takes only that file away.
    let files = sync_accounts(
        root.path(),
        &folder,
        &[(two.clone(), "print(2)".to_owned())],
    );
    assert_eq!(files.len(), 1);
    assert!(!folder.join(&one).exists() && folder.join(&two).exists());
    for kept in ["mine.lua", "suigin-heartbeat.lua", "suigin-remote-a.lua"] {
        assert!(folder.join(kept).exists(), "{kept}");
    }

    // A name that is not ours, or that could leave the folder, is never written or removed.
    let odd = format!("{ACCOUNT}../x.lua");
    fs::write(folder.join("suigin-account-weird.txt"), "kept").unwrap();
    sync_accounts(
        root.path(),
        &folder,
        &[(two.clone(), "print(2)".to_owned()), (odd, "no".to_owned())],
    );
    assert!(!folder.join("x.lua").exists());
    let outside = tempfile::tempdir().unwrap();
    assert!(folder.join(&two).exists());
    let refused = sync_accounts(outside.path(), &folder, &[]);
    assert!(refused[0].problem.is_some());
    assert!(folder.join(&two).exists());

    // Everything of ours for accounts goes when the host is no longer approved.
    sync(root.path(), &folder, None);
    assert!(!folder.join(&two).exists());
    assert!(folder.join("mine.lua").exists());
    assert!(folder.join("suigin-account-weird.txt").exists());
}
