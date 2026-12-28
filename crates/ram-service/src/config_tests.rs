use super::*;

#[test]
fn only_the_app_beside_the_installer_is_ever_accepted() {
    let folder = tempfile::tempdir().unwrap();
    assert!(app_in(folder.path()).is_err(), "no app yet");
    fs::write(folder.path().join(APP), b"fake").unwrap();
    let app = app_in(folder.path()).unwrap();
    assert_eq!(check(&app), Ok(()));
    let other = app.with_file_name("evil.exe");
    fs::write(&other, b"fake").unwrap();
    for path in [
        other,
        PathBuf::from(APP),
        PathBuf::from(r"\\server\share\suigin-app.exe"),
        app.parent().unwrap().join("gone").join(APP),
        // The same file by another spelling is not the kept path.
        app.parent()
            .unwrap()
            .join(".")
            .join("x")
            .join("..")
            .join(APP),
    ] {
        assert!(check(&path).is_err(), "{}", path.display());
    }
    fs::remove_file(&app).unwrap();
    fs::create_dir(&app).unwrap();
    assert!(check(&app).is_err(), "a folder");
}

#[test]
fn a_junction_on_the_way_to_the_app_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let real = folder.path().join("real");
    fs::create_dir(&real).unwrap();
    fs::write(real.join(APP), b"fake").unwrap();
    let link = folder.path().join("link");
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&link)
        .arg(&real)
        .output()
        .unwrap();
    assert!(made.status.success());
    assert!(check(&plain(link.join(APP))).is_err());
}
