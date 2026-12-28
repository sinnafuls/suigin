use std::process::Command;

use tempfile::tempdir;

use super::*;

fn make(root: &Path, folders: &[&str]) {
    for folder in folders {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
}

/// A junction, which needs no special right.
fn junction(link: &Path, to: &Path) {
    let done = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(to)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

fn heartbeat_on() -> ScriptSettings {
    ScriptSettings {
        heartbeat: true,
        ..ScriptSettings::default()
    }
}

#[test]
fn the_known_layouts_are_found() {
    let cases: [(HostKind, &[&str], &[&str], &str); 5] = [
        (
            HostKind::Volt,
            &["autoexec", "workspace"],
            &["autoexec"],
            "workspace",
        ),
        (
            HostKind::Seliware,
            &["seliware-autoexec", "seliware-workspace"],
            &["seliware-autoexec"],
            "seliware-workspace",
        ),
        (
            HostKind::Wave,
            &["Autoexecute", "workspace"],
            &["Autoexecute"],
            "workspace",
        ),
        (
            HostKind::Potassium,
            &["autoexec", "workspace"],
            &["autoexec"],
            "workspace",
        ),
        (
            HostKind::Custom,
            &["bin/autoexec", "workspace", "seliware-autoexec"],
            &["bin/autoexec"],
            "workspace",
        ),
    ];
    for (kind, folders, autoexec, workspace) in cases {
        let root = tempdir().unwrap();
        make(root.path(), folders);
        let host = discover(kind, root.path(), None).unwrap();
        let expected: Vec<_> = autoexec.iter().map(|f| root.path().join(f)).collect();
        assert_eq!(host.autoexec, expected, "{kind:?}");
        assert_eq!(
            host.workspace,
            Some(root.path().join(workspace)),
            "{kind:?}"
        );
        assert_eq!(program(kind, root.path()), None);
    }
}

#[test]
fn the_program_is_the_one_beside_the_folders() {
    let root = tempdir().unwrap();
    for (kind, name) in [
        (HostKind::Volt, "tauri-app.exe"),
        (HostKind::Seliware, "app.exe"),
    ] {
        fs::write(root.path().join(name), b"").unwrap();
        assert_eq!(program(kind, root.path()), Some(root.path().join(name)));
    }
}

#[test]
fn unfit_roots_are_refused() {
    let root = tempdir().unwrap();
    make(root.path(), &["a/b/c/d/autoexec"]);
    for bad in [
        Path::new(r"\\server\share\Volt"),
        Path::new(r"relative\Volt"),
        Path::new(r"C:\"),
        // Deeper than folders are looked for.
        root.path(),
    ] {
        assert!(discover(HostKind::Custom, bad, None).is_err(), "{bad:?}");
    }
}

#[test]
fn a_link_cannot_lead_writes_or_reads_out_of_the_root() {
    let outer = tempdir().unwrap();
    let root = outer.path().join("Volt");
    let elsewhere = outer.path().join("elsewhere");
    make(&root, &["autoexec"]);
    make(&elsewhere, &["autoexec"]);
    fs::write(elsewhere.join("fake.heartbeat.json"), b"{}").unwrap();
    junction(&root.join("linked"), &elsewhere);
    junction(&root.join("workspace"), &elsewhere);

    let host = discover(HostKind::Volt, &root, None).unwrap();
    assert_eq!(host.autoexec, [root.join("autoexec")]);
    assert_eq!(host.workspace, None);
    // As if approved before the link took the folder's place.
    let through = root.join("linked").join("autoexec");
    let files = sync(&root, &through, Some(&heartbeat_on()));
    assert!(files[0].problem.is_some(), "{files:?}");
    assert!(!elsewhere.join("autoexec").join(NAMES[0]).exists());
    let read = read(&root, &root.join("workspace"), "fake", ".heartbeat.json");
    assert!(matches!(read, Some(Err(_))), "{read:?}");
}

#[test]
fn scripts_are_written_kept_marked_and_removed() {
    let root = tempdir().unwrap();
    make(root.path(), &["autoexec"]);
    let folder = root.path().join("autoexec");
    let own = folder.join("mine.lua");
    fs::write(&own, "print(1)").unwrap();
    let path = folder.join(NAMES[0]);
    let mut settings = heartbeat_on();

    assert_eq!(sync(root.path(), &folder, Some(&settings))[0].problem, None);
    assert_eq!(fs::read(&path).unwrap(), HEARTBEAT.as_bytes());
    let written = fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    sync(root.path(), &folder, Some(&settings));
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);

    fs::write(&path, b"\xEF\xBB\xBFold").unwrap();
    sync(root.path(), &folder, Some(&settings));
    assert_eq!(
        fs::read(&path).unwrap(),
        [BOM, HEARTBEAT.as_bytes()].concat()
    );

    // No address, no file; an address counts only once it is accepted.
    settings.tracker.url = "https://example.com/t".to_owned();
    sync(root.path(), &folder, Some(&settings));
    let tracker = folder.join(NAMES[2]);
    assert!(!tracker.exists());
    settings.tracker.accepted_url = Some(settings.tracker.url.clone());
    sync(root.path(), &folder, Some(&settings));
    let text = fs::read_to_string(&tracker).unwrap();
    assert!(text.contains("HttpGet(\"https://example.com/t\")"));
    assert!(!text.contains("_G.Config"));

    sync(root.path(), &folder, None);
    let left: Vec<_> = fs::read_dir(&folder).unwrap().flatten().collect();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].path(), own);
}

#[test]
fn an_address_that_could_end_the_quotes_is_refused() {
    for (url, fine) in [
        ("https://example.com/a?b=1", true),
        ("http://example.com/a", false),
        ("https://", false),
        ("https://e.com/\"))() os.exit()--", false),
        ("https://e.com/a b", false),
        ("https://e.com/a\\n", false),
    ] {
        assert_eq!(usable_url(url), fine, "{url}");
    }
}

#[test]
fn reading_is_capped_and_takes_only_usernames() {
    let root = tempdir().unwrap();
    make(root.path(), &["workspace"]);
    let folder = root.path().join("workspace");
    let big = vec![b' '; MOST_BYTES as usize + 1];
    fs::write(folder.join("big.stats.json"), big).unwrap();
    let read = |name| super::read(root.path(), &folder, name, ".stats.json");
    assert!(matches!(read("big"), Some(Err(_))));
    assert!(read("nobody").is_none());
    assert!(read(r"..\big").is_none());
}
