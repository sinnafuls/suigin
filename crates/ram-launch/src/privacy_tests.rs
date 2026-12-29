use super::*;

const DIRTY: &str = r#"{ "Theme" : "dark", "Username":"FAKE-NAME","UserId":"123456", "Big": 12345678901234567890123, "AppInstallationId":"FAKE-A","BrowserTrackerId":"FAKE-B","WinInstallerDiceRoll":"7","WinPreExpDiceRoll":"8",
"u_123456":{"a":1},"player_123":1,"GUAC:123456:x":"y","12":"kept","Map":{"123456":1,"spaced" : [ 1,  2 ]},
"Nested":"{\"123456\":{\"n\":1},\"keep\":\"\\u00e9 x\"}","Clean":"{ \"keep\" :  1 }","List":[{"u_999":1},2],"NotJson":"{oops"}"#;

#[test]
fn accounts_go_and_everything_else_stays_as_written() {
    let (clean, removed) = scrub(DIRTY, false).unwrap().unwrap();
    assert_eq!(
        clean,
        r#"{"Theme":"dark","Big":12345678901234567890123,"AppInstallationId":"FAKE-A","BrowserTrackerId":"FAKE-B","WinInstallerDiceRoll":"7","WinPreExpDiceRoll":"8","12":"kept","Map":{"spaced":[ 1,  2 ]},"Nested":"{\"keep\":\"\\u00e9 x\"}","Clean":"{ \"keep\" :  1 }","List":[{},2],"NotJson":"{oops"}"#
    );
    assert_eq!(removed, 8);
    assert!(scrub(&clean, false).unwrap().is_none(), "a second pass");
}

#[test]
fn install_ids_go_only_when_asked_and_only_those_four() {
    let (kept, _) = scrub(DIRTY, false).unwrap().unwrap();
    let (reset, removed) = scrub(&kept, true).unwrap().unwrap();
    assert_eq!(removed, 4);
    for key in INSTALL_KEYS {
        assert!(kept.contains(key) && !reset.contains(key), "{key}");
    }
    assert!(reset.contains("Theme") && reset.contains("NotJson"));
}

#[test]
fn every_account_key_goes() {
    for key in ACCOUNT_KEYS {
        let text = format!(r#"{{"{key}":"FAKE","x":1}}"#);
        let clean = scrub(&text, false).unwrap();
        assert_eq!(clean, Some((r#"{"x":1}"#.to_owned(), 1)), "{key}");
    }
}

#[test]
fn keys_that_name_a_user() {
    for (key, user) in [
        ("123", true),
        ("u_123456", true),
        ("player_123", true),
        ("GUAC:1:", true),
        ("GUAC:1:rest:of", true),
        ("12", false),
        ("u_12", false),
        ("u_player_123", false),
        ("123a", false),
        ("GUAC::x", false),
        ("GUAC:12", false),
        ("", false),
    ] {
        assert_eq!(names_a_user(key), user, "{key}");
    }
}

#[test]
fn both_files_are_cleaned_once() {
    let folder = tempfile::tempdir().unwrap();
    let (cookies, storage) = (folder.path().join(COOKIES), folder.path().join(STORAGE));
    let missing = clean(folder.path(), false);
    assert_eq!(missing.cookies, FileClean::Missing);
    assert_eq!(missing.storage, FileClean::Missing);

    std::fs::write(&cookies, "FAKE-COOKIE").unwrap();
    std::fs::write(&storage, DIRTY).unwrap();
    let first = clean(folder.path(), false);
    assert_eq!(first.cookies, FileClean::Cleaned);
    assert_eq!((first.storage, first.removed), (FileClean::Cleaned, 8));
    assert_eq!(std::fs::read(&cookies).unwrap(), b"");
    assert!(!format!("{first:?}").contains("FAKE"));

    let second = clean(folder.path(), false);
    assert_eq!(second.cookies, FileClean::AlreadyClean);
    assert_eq!(second.storage, FileClean::AlreadyClean);
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
}

#[test]
fn what_is_not_understood_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let storage = folder.path().join(STORAGE);
    let deep = format!(r#"{{"a":{}1{}}}"#, "[".repeat(40), "]".repeat(40));
    for text in ["[1]", "{", "FAKE", r#"{"Username":1} x"#, &deep] {
        std::fs::write(&storage, text).unwrap();
        assert_eq!(clean(folder.path(), true).storage, FileClean::Failed);
        assert_eq!(std::fs::read_to_string(&storage).unwrap(), text);
    }
    let huge = File::create(&storage).unwrap();
    huge.set_len(LARGEST_STORAGE + 1).unwrap();
    drop(huge);
    assert_eq!(clean(folder.path(), true).storage, FileClean::Failed);
    assert_eq!(size(&storage).unwrap(), Some(LARGEST_STORAGE + 1));
}

#[test]
fn a_file_in_use_is_reported_and_unchanged() {
    let folder = tempfile::tempdir().unwrap();
    for (name, text) in [(COOKIES, "FAKE-COOKIE"), (STORAGE, DIRTY)] {
        std::fs::write(folder.path().join(name), text).unwrap();
    }
    let held = [COOKIES, STORAGE].map(|name| files::hold_open(&folder.path().join(name)).unwrap());
    let report = clean(folder.path(), true);
    assert!(!report.complete());
    assert_eq!(report.cookies, FileClean::Failed);
    assert_eq!(report.storage, FileClean::Failed);
    drop(held);
    let left = std::fs::read_to_string(folder.path().join(STORAGE)).unwrap();
    assert_eq!(left, DIRTY);
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
}
