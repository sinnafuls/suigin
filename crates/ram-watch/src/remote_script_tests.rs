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
