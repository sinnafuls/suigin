//! The whole path against a mock server, with a key pair made for each test run.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use minisign::{KeyAlgorithm, KeyPair};
use ram_core::Explain;
use ram_core::error::NetworkFailure;
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;

mod chaos;
use crate::manifest::{digest, file_name, hex};
use crate::portable::{JOURNAL, install_with, old};

const PROGRAM: &str = "suigin-app.exe";

/// Ed25519, because signing with the other algorithm is slow in a debug build.
fn keys() -> KeyPair {
    KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap()
}

fn sign(keys: &KeyPair, bytes: &[u8]) -> String {
    minisign::sign(Some(&keys.pk), &keys.sk, Cursor::new(bytes), None, None)
        .unwrap()
        .into_string()
}

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

/// What the server holds for one release.
struct Published {
    manifest: Vec<u8>,
    signature: Option<String>,
    name: String,
    package: Vec<u8>,
}

impl Published {
    fn new(keys: &KeyPair, number: &str, kind: InstallKind, package: Vec<u8>) -> Self {
        let name = file_name(&version(number), kind);
        let manifest = serde_json::to_vec(&json!({
            "product": "suigin",
            "version": number,
            "files": [{ "name": name, "size": package.len(), "sha256": hex(&digest(&package)) }],
        }))
        .unwrap();
        let signature = Some(sign(keys, &manifest));
        Self {
            manifest,
            signature,
            name,
            package,
        }
    }
}

struct Rig {
    server: MockServer,
    keys: KeyPair,
    folder: TempDir,
}

impl Rig {
    async fn new() -> Self {
        Self {
            server: MockServer::start().await,
            keys: keys(),
            folder: TempDir::new().unwrap(),
        }
    }

    fn config(&self) -> Config {
        let key = self.keys.pk.to_base64();
        let mut config = Config::from_build(Some("someone/suigin"), Some(&key)).unwrap();
        config.api = Url::parse(&self.server.uri()).unwrap();
        config.web = config.api.clone();
        config.downloads = self.folder.path().to_owned();
        config
    }

    fn updater_with(&self, config: Config) -> Updater {
        let origin = config.api.clone();
        Updater::with(config, "1.2.0", Some(origin)).unwrap()
    }

    fn updater(&self) -> Updater {
        self.updater_with(self.config())
    }

    async fn serve(&self, at: &str, reply: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(reply)
            .mount(&self.server)
            .await;
    }

    async fn latest(&self, tag: &str, draft: bool, prerelease: bool) {
        let body =
            json!({ "tag_name": tag, "draft": draft, "prerelease": prerelease, "body": "notes" });
        self.serve(
            "/repos/someone/suigin/releases/latest",
            ResponseTemplate::new(200).set_body_json(body),
        )
        .await;
    }

    async fn publish(&self, tag: &str, release: &Published) {
        let base = format!("/someone/suigin/releases/download/{tag}");
        let ok = |bytes: &[u8]| ResponseTemplate::new(200).set_body_bytes(bytes);
        self.serve(&format!("{base}/update.json"), ok(&release.manifest))
            .await;
        if let Some(signature) = &release.signature {
            self.serve(
                &format!("{base}/update.json.minisig"),
                ok(signature.as_bytes()),
            )
            .await;
        }
        self.serve(&format!("{base}/{}", release.name), ok(&release.package))
            .await;
    }

    /// An installed program of the old version.
    fn program(&self) -> PathBuf {
        let exe = self.folder.path().join(PROGRAM);
        fs::write(&exe, b"old program").unwrap();
        fs::write(self.folder.path().join("LICENSE.txt"), b"old licence").unwrap();
        exe
    }

    /// Offers `1.3.0` and tries to install what `release` says.
    async fn install(&self, release: &Published) -> Result<Installed, UpdateError> {
        self.latest("v1.3.0", false, false).await;
        self.publish("v1.3.0", release).await;
        let updater = self.updater();
        let Check::Available(offer) = updater.check(None).await.unwrap() else {
            panic!("no offer");
        };
        updater.download_and_install(&offer, &self.program()).await
    }

    fn newer(&self) -> Published {
        Published::new(&self.keys, "1.3.0", InstallKind::Portable, package())
    }

    fn assert_untouched(&self) {
        assert_eq!(
            fs::read(self.folder.path().join(PROGRAM)).unwrap(),
            b"old program"
        );
        assert_eq!(names(self.folder.path()), ["LICENSE.txt", PROGRAM]);
    }
}

fn package() -> Vec<u8> {
    zip_of(&[
        (PROGRAM, b"new program"),
        ("LICENSE.txt", b"new licence"),
        ("suigin.exe", b"added"),
    ])
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "update.lock")
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn offers_only_a_newer_release() {
    for (tag, offered) in [
        ("v1.3.0", true),
        ("v1.2.1", true),
        ("v1.2.0", false),
        ("v1.2.0+build5", false),
        ("v1.1.9", false),
        ("v1.3.0-beta.1", false),
    ] {
        let rig = Rig::new().await;
        rig.latest(tag, false, false).await;
        let check = rig.updater().check(None).await.unwrap();
        assert_eq!(matches!(check, Check::Available(_)), offered, "{tag}");
    }
}

#[tokio::test]
async fn a_tag_that_is_not_v_and_a_version_is_refused() {
    for tag in [
        "1.3.0",
        "V1.3.0",
        "vv1.3.0",
        " v1.3.0",
        "v1.3.0\n",
        "v1.3.0/../../../../other/repo/releases/download/v1.3.0",
        "v1.3.0-../..",
        "v1.3.0+%2e%2e",
        "../v1.3.0",
    ] {
        let rig = Rig::new().await;
        rig.latest(tag, false, false).await;
        let error = rig.updater().check(None).await.unwrap_err();
        assert!(matches!(error, UpdateError::Malformed(_)), "{tag}: {error}");
    }
}

#[tokio::test]
async fn ignores_drafts_and_prereleases() {
    for (draft, prerelease) in [(true, false), (false, true)] {
        let rig = Rig::new().await;
        rig.latest("v2.0.0", draft, prerelease).await;
        assert_eq!(rig.updater().check(None).await.unwrap(), Check::UpToDate);
    }
}

#[tokio::test]
async fn a_skipped_version_is_not_offered_but_a_later_one_is() {
    let rig = Rig::new().await;
    rig.latest("v1.3.0", false, false).await;
    let updater = rig.updater();
    let skipped = version("1.3.0");
    assert_eq!(
        updater.check(Some(&skipped)).await.unwrap(),
        Check::Skipped(skipped)
    );
    let earlier = version("1.2.5");
    assert!(matches!(
        updater.check(Some(&earlier)).await.unwrap(),
        Check::Available(release) if release.notes() == "notes"
    ));
}

#[tokio::test]
async fn bad_answers_are_typed_errors() {
    let cases = [
        ResponseTemplate::new(200).set_body_string("<html>"),
        ResponseTemplate::new(200).set_body_json(json!({ "tag_name": "v9.0.0" })),
        ResponseTemplate::new(200)
            .set_body_json(json!({ "tag_name": "soon", "draft": false, "prerelease": false })),
        ResponseTemplate::new(404),
        ResponseTemplate::new(429).insert_header("retry-after", "7"),
        ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0"),
        ResponseTemplate::new(500),
        ResponseTemplate::new(200).set_body_bytes(vec![b' '; 2 * 1024 * 1024]),
    ];
    let mut seen = Vec::new();
    for reply in cases {
        let rig = Rig::new().await;
        rig.serve("/repos/someone/suigin/releases/latest", reply)
            .await;
        let error = rig.updater().check(None).await.unwrap_err();
        assert!(!error.explain().next_step.is_empty());
        seen.push(format!("{error:?}"));
    }
    assert_eq!(
        seen,
        [
            r#"Malformed("the release list")"#,
            r#"Malformed("the release list")"#,
            r#"Malformed("the release version")"#,
            "NotFound",
            "RateLimited { retry_after: Some(7s) }",
            "RateLimited { retry_after: None }",
            "Server(500)",
            "TooLarge",
        ]
    );
}

#[tokio::test]
async fn the_request_says_nothing_about_the_user() {
    let rig = Rig::new().await;
    rig.latest("v1.3.0", false, false).await;
    rig.updater().check(None).await.unwrap();
    let requests = rig.server.received_requests().await.unwrap();
    let mut headers: Vec<&str> = requests[0].headers.keys().map(|k| k.as_str()).collect();
    headers.sort_unstable();
    assert_eq!(headers, ["accept", "host", "user-agent"]);
    assert_eq!(requests[0].headers["user-agent"], "suigin-updater");
    assert_eq!(requests[0].url.query(), None);
}

#[tokio::test]
async fn a_signed_release_replaces_a_portable_copy() {
    let rig = Rig::new().await;
    let done = rig.install(&rig.newer()).await.unwrap();
    assert_eq!(done, Installed::RestartNeeded);
    let folder = rig.folder.path();
    assert_eq!(fs::read(folder.join(PROGRAM)).unwrap(), b"new program");
    assert_eq!(fs::read(folder.join("suigin.exe")).unwrap(), b"added");
    recover(&folder.join(PROGRAM)).unwrap();
    assert_eq!(names(folder), ["LICENSE.txt", PROGRAM, "suigin.exe"]);
}

/// What minisign 2 makes by default; its signatures are far larger.
#[tokio::test]
async fn an_slh_dsa_key_works_too() {
    let mut rig = Rig::new().await;
    rig.keys = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::SlhDsa).unwrap();
    let done = rig.install(&rig.newer()).await.unwrap();
    assert_eq!(done, Installed::RestartNeeded);
}

/// Every refusal happens before anything on disk changes.
async fn refuses(break_it: impl FnOnce(&Rig, &mut Published)) -> UpdateError {
    let rig = Rig::new().await;
    let mut release = rig.newer();
    break_it(&rig, &mut release);
    let error = rig.install(&release).await.unwrap_err();
    rig.assert_untouched();
    error
}

#[tokio::test]
async fn refuses_a_signature_from_another_key() {
    let error = refuses(|_, release| {
        release.signature = Some(sign(&keys(), &release.manifest));
    })
    .await;
    assert!(matches!(error, UpdateError::BadSignature), "{error:?}");
}

#[tokio::test]
async fn refuses_a_release_without_a_signature() {
    let error = refuses(|_, release| release.signature = None).await;
    assert!(matches!(error, UpdateError::SignatureMissing), "{error:?}");
}

#[tokio::test]
async fn refuses_an_altered_manifest() {
    let error = refuses(|_, release| release.manifest.push(b' ')).await;
    assert!(matches!(error, UpdateError::BadSignature), "{error:?}");
}

#[tokio::test]
async fn refuses_an_altered_file() {
    let error = refuses(|_, release| {
        let last = release.package.len() - 1;
        release.package[last] ^= 1;
    })
    .await;
    assert!(matches!(error, UpdateError::Mismatch(_)), "{error:?}");
}

#[tokio::test]
async fn refuses_an_oversized_download() {
    let error = refuses(|_, release| release.package.extend([0; 4096])).await;
    assert!(matches!(error, UpdateError::TooLarge), "{error:?}");
}

#[tokio::test]
async fn refuses_a_truncated_download() {
    let error = refuses(|_, release| {
        release.package.truncate(release.package.len() / 2);
    })
    .await;
    assert!(matches!(error, UpdateError::Truncated), "{error:?}");
}

#[tokio::test]
async fn refuses_an_old_signed_release_replayed_as_a_new_one() {
    let error = refuses(|rig, release| {
        let old = Published::new(&rig.keys, "1.0.0", InstallKind::Portable, package());
        // Genuine old bytes and signature, served under the new tag and name.
        release.manifest = old.manifest;
        release.signature = old.signature;
    })
    .await;
    assert!(
        matches!(error, UpdateError::Mismatch("another version")),
        "{error:?}"
    );
}

#[tokio::test]
async fn refuses_a_file_the_signature_does_not_name() {
    let error = refuses(|rig, release| {
        let other = Published::new(&rig.keys, "1.3.0", InstallKind::Installed, package());
        release.manifest = other.manifest;
        release.signature = other.signature;
    })
    .await;
    assert!(
        matches!(error, UpdateError::Mismatch("the file is not listed")),
        "{error:?}"
    );
}

#[tokio::test]
async fn refuses_a_signed_zip_that_reaches_outside_its_folder() {
    for bad in [
        "../evil.exe",
        "C:/evil.exe",
        "/evil.exe",
        "unins000.exe",
        "update.journal.",
        JOURNAL,
    ] {
        let rig = Rig::new().await;
        let package = zip_of(&[(PROGRAM, b"new"), (bad, b"evil")]);
        let release = Published::new(&rig.keys, "1.3.0", InstallKind::Portable, package);
        let result = rig.install(&release).await;
        let error = result.expect_err(bad);
        rig.assert_untouched();
        assert!(
            matches!(error, UpdateError::BadPackage(_)),
            "{bad}: {error:?}"
        );
    }
}

#[tokio::test]
async fn follows_no_redirect_to_http_or_to_another_host() {
    let elsewhere = MockServer::start().await;
    for target in [
        "http://github.com/x".to_owned(),
        "https://evil.example/x".to_owned(),
        format!("{}/x", elsewhere.uri()),
    ] {
        let rig = Rig::new().await;
        rig.serve(
            "/repos/someone/suigin/releases/latest",
            ResponseTemplate::new(302).insert_header("location", target.as_str()),
        )
        .await;
        let error = rig.updater().check(None).await.unwrap_err();
        assert!(
            matches!(error, UpdateError::RedirectRefused),
            "{target}: {error:?}"
        );
    }
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn gives_up_on_a_server_that_does_not_answer() {
    let rig = Rig::new().await;
    rig.serve(
        "/repos/someone/suigin/releases/latest",
        ResponseTemplate::new(200).set_delay(Duration::from_secs(60)),
    )
    .await;
    let mut config = rig.config();
    config.limits.reply = Duration::from_millis(100);
    let error = rig.updater_with(config).check(None).await.unwrap_err();
    assert!(
        matches!(error, UpdateError::Network(NetworkFailure::Timeout)),
        "{error:?}"
    );
}

#[test]
fn a_build_without_a_repository_and_key_has_updates_off() {
    let key = keys().pk.to_base64();
    for (repository, public_key) in [
        (None, Some(key.as_str())),
        (Some("someone/suigin"), None),
        (Some(""), Some(key.as_str())),
        (Some("someone/suigin"), Some("")),
        (Some("someone/../x"), Some(key.as_str())),
    ] {
        assert!(Config::from_build(repository, public_key).is_none());
    }
    // The test build itself is such a build.
    if option_env!("RAM_UPDATE_PUBLIC_KEY").is_none() {
        assert!(!updates_enabled());
        assert!(matches!(Updater::new("1.0.0"), Err(UpdateError::Disabled)));
    }
}

#[test]
fn the_uninstaller_marks_an_installed_copy() {
    let folder = TempDir::new().unwrap();
    let exe = folder.path().join(PROGRAM);
    assert_eq!(InstallKind::of(&exe), InstallKind::Portable);
    fs::write(folder.path().join("unins000.exe"), b"").unwrap();
    assert_eq!(InstallKind::of(&exe), InstallKind::Installed);
}

// ------------------------------------------------------------- installed copy

#[tokio::test]
async fn an_installed_copy_downloads_the_installer() {
    let rig = Rig::new().await;
    let release = Published::new(
        &rig.keys,
        "1.3.0",
        InstallKind::Installed,
        b"setup".to_vec(),
    );
    rig.latest("v1.3.0", false, false).await;
    rig.publish("v1.3.0", &release).await;
    let updater = rig.updater();
    let Check::Available(offer) = updater.check(None).await.unwrap() else {
        panic!("no offer");
    };
    let bytes = updater.download(&offer, InstallKind::Installed).await;
    assert_eq!(bytes.unwrap(), b"setup");
}

#[test]
fn the_installer_runs_the_verified_bytes_and_nothing_can_change_them() {
    let downloads = TempDir::new().unwrap();
    let exe = Path::new("C:\\Apps\\Suigin").join(PROGRAM);
    let mut ran = Vec::new();
    installer::start_with(b"verified", &exe, downloads.path(), |setup, arguments| {
        assert!(fs::write(setup, b"swapped").is_err(), "overwritten");
        assert!(fs::remove_file(setup).is_err(), "deleted");
        assert!(fs::rename(setup, setup.with_extension("x")).is_err());
        let folder = setup.parent().unwrap();
        assert!(fs::rename(folder, folder.with_extension("x")).is_err());
        assert_eq!(fs::read(setup)?, b"verified");
        ran = arguments.to_vec();
        Ok(())
    })
    .unwrap();
    assert!(ran.contains(&OsString::from("/DIR=C:\\Apps\\Suigin")));
    assert!(ran.contains(&OsString::from("/SILENT")));
    installer::remove_old_downloads(downloads.path());
    assert!(names(downloads.path()).is_empty());
}

#[test]
fn a_file_changed_before_it_was_locked_is_not_run() {
    let folder = TempDir::new().unwrap();
    let setup = folder.path().join("setup.exe");
    fs::write(&setup, b"swapped!").unwrap();
    assert!(matches!(
        installer::hold_verified(&setup, b"verified"),
        Err(UpdateError::Mismatch(_))
    ));
}

#[test]
fn a_failed_start_of_the_installer_leaves_nothing() {
    let downloads = TempDir::new().unwrap();
    let exe = Path::new("C:\\Apps").join(PROGRAM);
    let result = installer::start_with(b"x", &exe, downloads.path(), |_, _| {
        Err(io::ErrorKind::PermissionDenied.into())
    });
    assert!(result.is_err());
    assert!(names(downloads.path()).is_empty());
}

// ------------------------------------------------------- replacing the files

/// A program that runs until killed, standing in for the app.
struct Running(Child);

impl Running {
    fn start(exe: &Path) -> Self {
        let system = std::env::var_os("SystemRoot").unwrap();
        fs::copy(Path::new(&system).join("System32").join("cmd.exe"), exe).unwrap();
        let child = Command::new(exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_running_program_is_replaced() {
    let folder = TempDir::new().unwrap();
    let exe = folder.path().join(PROGRAM);
    let mut running = Running::start(&exe);
    let previous = fs::read(&exe).unwrap();

    portable::install(&package(), &exe).unwrap();

    assert_eq!(fs::read(&exe).unwrap(), b"new program");
    assert_eq!(fs::read(old(&exe)).unwrap(), previous);
    assert!(running.0.try_wait().unwrap().is_none(), "it stopped");
    // The old copy cannot go while it runs; the next start removes it.
    recover(&exe).unwrap();
    assert!(old(&exe).exists());
    drop(running);
    recover(&exe).unwrap();
    assert_eq!(names(folder.path()), ["LICENSE.txt", PROGRAM, "suigin.exe"]);
}

fn old_copy() -> (TempDir, PathBuf) {
    let folder = TempDir::new().unwrap();
    let exe = folder.path().join(PROGRAM);
    fs::write(&exe, b"old program").unwrap();
    fs::write(folder.path().join("LICENSE.txt"), b"old licence").unwrap();
    (folder, exe)
}

fn assert_old(folder: &Path, step: usize) {
    assert_eq!(
        fs::read(folder.join(PROGRAM)).unwrap(),
        b"old program",
        "step {step}"
    );
    assert_eq!(
        fs::read(folder.join("LICENSE.txt")).unwrap(),
        b"old licence",
        "step {step}"
    );
    assert_eq!(names(folder), ["LICENSE.txt", PROGRAM], "step {step}");
}

/// Two files are moved aside and three moved in.
const RENAMES: usize = 5;

#[test]
fn a_failure_at_any_step_leaves_the_old_version() {
    for failing in 0..RENAMES {
        let (folder, exe) = old_copy();
        let calls = AtomicUsize::new(0);
        let result = install_with(&package(), &exe, &|from, to| {
            if calls.fetch_add(1, Ordering::SeqCst) == failing {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            fs::rename(from, to)
        });
        assert!(matches!(result, Err(UpdateError::Io(_))), "step {failing}");
        assert_old(folder.path(), failing);
    }
}

/// From step `stopped` on nothing can be renamed, as after a power cut: even
/// the undo fails, and the next start has to finish it.
#[test]
fn an_interrupted_update_is_undone_at_the_next_start() {
    for stopped in 0..RENAMES {
        let (folder, exe) = old_copy();
        let calls = AtomicUsize::new(0);
        let result = install_with(&package(), &exe, &|from, to| {
            if calls.fetch_add(1, Ordering::SeqCst) >= stopped {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            fs::rename(from, to)
        });
        assert!(result.is_err());
        recover(&exe).unwrap();
        assert_old(folder.path(), stopped);
    }
}

/// A killed process leaves its journal and staging folder, with no undo at all.
#[test]
fn a_killed_update_is_undone_including_added_files() {
    let (folder, exe) = old_copy();
    let at = folder.path();
    let staging = at.join(".update-killed");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join(PROGRAM), b"new program").unwrap();
    // LICENSE.txt and suigin.exe had been moved in; the program had not.
    fs::rename(at.join("LICENSE.txt"), old(&at.join("LICENSE.txt"))).unwrap();
    fs::write(at.join("LICENSE.txt"), b"new licence").unwrap();
    fs::write(at.join("suigin.exe"), b"added").unwrap();
    fs::write(
        at.join(JOURNAL),
        format!("swapping\n=LICENSE.txt\n+suigin.exe\n={PROGRAM}\n"),
    )
    .unwrap();

    recover(&exe).unwrap();
    assert_old(at, 0);
}

#[test]
fn a_package_without_this_program_changes_nothing() {
    let (folder, exe) = old_copy();
    let result = portable::install(&zip_of(&[("other.exe", b"x")]), &exe);
    assert!(matches!(result, Err(UpdateError::BadPackage(_))));
    assert_old(folder.path(), 0);
}

/// The recovery is itself killed part way, then run again.
#[test]
fn undoing_twice_never_removes_a_restored_file() {
    let (folder, exe) = old_copy();
    let at = folder.path();
    // A killed run whose first file was already put back.
    fs::create_dir(at.join(".update-killed")).unwrap();
    fs::write(
        at.join(JOURNAL),
        format!("swapping\n=LICENSE.txt\n+suigin.exe\n={PROGRAM}\n"),
    )
    .unwrap();

    recover(&exe).unwrap();
    assert_old(at, 0);
}

/// An older copy that cannot be removed must not be mistaken for this one.
#[test]
fn a_stuck_leftover_stops_the_update_without_downgrading() {
    let (folder, exe) = old_copy();
    let stuck = old(&exe);
    // Cannot be removed as a file, like a program that is still running.
    fs::create_dir(&stuck).unwrap();
    assert!(portable::install(&package(), &exe).is_err());
    fs::remove_dir(&stuck).unwrap();
    assert_old(folder.path(), 0);
}

/// Killed after the last rename but before the commit: the new program is the
/// one that starts and undoes it.
#[test]
fn an_undo_from_the_new_running_program_restores_everything() {
    let (folder, exe) = old_copy();
    let at = folder.path();
    fs::rename(&exe, old(&exe)).unwrap();
    let running = Running::start(&exe);
    fs::rename(at.join("LICENSE.txt"), old(&at.join("LICENSE.txt"))).unwrap();
    fs::write(at.join("LICENSE.txt"), b"new licence").unwrap();
    fs::write(
        at.join(JOURNAL),
        format!("swapping\n=LICENSE.txt\n={PROGRAM}\n"),
    )
    .unwrap();

    recover(&exe).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), b"old program");
    assert_eq!(fs::read(at.join("LICENSE.txt")).unwrap(), b"old licence");
    drop(running);
    // The file moved aside goes at the next update.
    portable::install(&package(), &exe).unwrap();
    assert!(!names(at).iter().any(|name| name.starts_with(".update-")));
}
