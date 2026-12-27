//! A damaged journal, and an update started while another holds the folder.

use std::fs;

use super::{PROGRAM, assert_old, names, old_copy, package};
use crate::portable::{self, JOURNAL};
use crate::{UpdateError, recover};

#[test]
fn a_damaged_journal_costs_no_file() {
    for journal in ["", "swapp", "\u{0}\u{0}\u{0}\u{0}", "done", "swapping\n"] {
        let (folder, exe) = old_copy();
        fs::write(folder.path().join(JOURNAL), journal).unwrap();

        recover(&exe).unwrap();

        assert_old(folder.path(), 0);
    }
}

#[test]
fn a_journal_cannot_name_files_outside_the_folder() {
    let outer = tempfile::tempdir().unwrap();
    let inner = outer.path().join("app");
    fs::create_dir(&inner).unwrap();
    let outside = outer.path().join("outside.txt");
    fs::write(&outside, b"keep").unwrap();
    let exe = inner.join(PROGRAM);
    fs::write(&exe, b"old program").unwrap();
    let absolute = outside.display();
    for state in ["swapping", "done"] {
        let journal = format!("{state}\n+..\\outside.txt\n+{absolute}\n=..\\outside.txt\n");
        fs::write(inner.join(JOURNAL), journal).unwrap();

        recover(&exe).unwrap();

        assert_eq!(fs::read(&outside).unwrap(), b"keep", "{state}");
        assert_eq!(names(&inner), [PROGRAM], "{state}");
    }
}

#[test]
fn an_update_while_another_holds_the_folder_changes_nothing() {
    let (folder, exe) = old_copy();
    let held = fs::File::create(folder.path().join("update.lock")).unwrap();
    held.lock().unwrap();

    let result = portable::install(&package(), &exe);

    assert!(matches!(result, Err(UpdateError::Busy)), "{result:?}");
    drop(held);
    assert_old(folder.path(), 0);
}
