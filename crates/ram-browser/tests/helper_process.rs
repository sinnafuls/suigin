//! `BrowserHost` against stub helpers. The stub is a copy of this binary, and
//! its file name says how it misbehaves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, process, thread};

use ram_browser::{BrowserError, BrowserHost, SignIn};
use ram_core::{AccountId, SecretString};
use tokio::time::{sleep, timeout};

const COOKIE: &str = "FAKE-COOKIE-1";
const PAGE: &str = "https://www.roblox.com/home";
const RERUN: &str = "RAM_BROWSER_STUB_RUN";

fn main() {
    let exe = env::current_exe().unwrap();
    let name = exe.file_stem().unwrap().to_string_lossy().into_owned();
    if let Some(mode) = name.strip_prefix("stub-") {
        return stub(mode, &exe);
    }
    if env::var_os(RERUN).is_none() {
        // Run again with variables the helper must not inherit.
        let status = process::Command::new(exe)
            .env(RERUN, "1")
            .env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--fake")
            .env("webview2_user_data_folder", "fake")
            .status()
            .unwrap();
        process::exit(status.code().unwrap_or(1));
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        timeout(Duration::from_secs(120), tests())
            .await
            .expect("the tests hung");
    });
}

fn stub(mode: &str, exe: &Path) {
    if mode == "exits" {
        process::exit(7);
    }
    if mode == "deaf" {
        thread::sleep(Duration::from_secs(600));
    }
    let mut input = std::io::stdin().lock();
    let mut header = [0; 4];
    input.read_exact(&mut header).unwrap();
    let mut request = vec![0; u32::from_le_bytes(header) as usize];
    input.read_exact(&mut request).unwrap();

    let mut seen: Vec<String> = env::args().collect();
    seen.extend(env::vars().map(|(name, value)| format!("{name}={value}")));
    fs::write(exe.with_extension("seen"), seen.join("\n")).unwrap();

    let mut out = std::io::stdout().lock();
    let mut raw = |bytes: &[u8]| {
        out.write_all(bytes).unwrap();
        out.flush().unwrap();
    };
    let frame = |body: &str| {
        let mut bytes = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
        bytes.extend_from_slice(body.as_bytes());
        bytes
    };
    match mode {
        "silent" => {}
        "rubbish" => raw(b"this is not the protocol at all"),
        "huge" => raw(&u32::MAX.to_le_bytes()),
        // Echoes the cookie where it does not belong.
        "echo" => raw(&frame(&format!(r#"{{"Failed":"{COOKIE}"}}"#))),
        "noruntime" => raw(&frame(r#"{"Failed":"RuntimeMissing"}"#)),
        "signs-in" => {
            raw(&frame(r#""Ready""#));
            raw(&frame(&format!(
                r#"{{"SignedIn":{{"cookie":"{COOKIE}"}}}}"#
            )));
        }
        "ready-then-silent" => raw(&frame(r#""Ready""#)),
        "ready-then-exits" => {
            raw(&frame(r#""Ready""#));
            thread::sleep(Duration::from_millis(100));
            process::exit(9);
        }
        "obeys" => {
            raw(&frame(r#""Ready""#));
            // Leaves when the host closes stdin, and records that it did.
            let _ = input.read(&mut [0; 1]);
            fs::write(exe.with_extension("closed"), "").unwrap();
            return;
        }
        other => panic!("unknown stub {other}"),
    }
    thread::sleep(Duration::from_secs(600));
}

struct Stubs {
    dir: tempfile::TempDir,
}

impl Stubs {
    fn path(&self, mode: &str) -> PathBuf {
        self.dir.path().join(format!("stub-{mode}.exe"))
    }

    fn host(&self, mode: &str) -> BrowserHost {
        let path = self.path(mode);
        if !path.exists() {
            fs::copy(env::current_exe().unwrap(), &path).unwrap();
        }
        BrowserHost::new(self.dir.path().join("profiles"), Some(path))
            // Generous: a new executable can be slow to start on a busy PC.
            .with_timeouts(Duration::from_secs(60), Duration::from_millis(500))
    }

    /// Windows refuses to delete the file of a running process.
    async fn assert_gone(&self, mode: &str) {
        for _ in 0..100 {
            if fs::remove_file(self.path(mode)).is_ok() {
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("the {mode} stub is still running");
    }
}

fn checked(error: BrowserError) -> BrowserError {
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains(COOKIE), "{shown}");
    error
}

async fn open_error(stubs: &Stubs, mode: &str) -> BrowserError {
    let cookie = SecretString::from(COOKIE);
    let result = stubs
        .host(mode)
        .open_as(AccountId::random(), &cookie, PAGE)
        .await;
    checked(result.expect_err(mode))
}

async fn tests() {
    let stubs = Stubs {
        dir: tempfile::tempdir().unwrap(),
    };
    let cookie = SecretString::from(COOKIE);

    let missing = stubs.dir.path().join("nothing.exe");
    let host = BrowserHost::new(stubs.dir.path(), Some(missing.clone()));
    assert_eq!(
        checked(host.sign_in().await.unwrap_err()),
        BrowserError::HelperMissing { path: missing }
    );

    // Nothing is started for input that is refused.
    let account = AccountId::random();
    for url in ["https://evil.example/", "roblox-player:1", "about:blank"] {
        let error = host.open_as(account, &cookie, url).await.unwrap_err();
        assert_eq!(error, BrowserError::UrlNotAllowed, "{url}");
    }
    for bad in ["", "FAKE-COOKIE-1; other=1", "FAKE-COOKIE-1\r\n"] {
        let result = host.open_as(account, &bad.into(), PAGE).await;
        assert_eq!(checked(result.unwrap_err()), BrowserError::InvalidCookie);
    }

    let exited = BrowserError::HelperExited { code: Some(7) };
    assert_eq!(open_error(&stubs, "exits").await, exited);
    for mode in ["silent", "deaf"] {
        let host = stubs
            .host(mode)
            .with_timeouts(Duration::from_secs(3), Duration::from_millis(500));
        let result = host.open_as(AccountId::random(), &cookie, PAGE).await;
        assert_eq!(checked(result.expect_err(mode)), BrowserError::HelperHung);
        stubs.assert_gone(mode).await;
    }
    for mode in ["rubbish", "huge", "echo"] {
        let error = open_error(&stubs, mode).await;
        assert!(
            matches!(error, BrowserError::Protocol(_)),
            "{mode}: {error}"
        );
        stubs.assert_gone(mode).await;
    }
    assert_eq!(
        open_error(&stubs, "noruntime").await,
        BrowserError::RuntimeMissing
    );

    // The cookie comes back, and was in neither arguments nor environment.
    for mode in ["signs-in", "obeys"] {
        let host = stubs.host(mode);
        if mode == "signs-in" {
            let SignIn::Cookie(got) = host.sign_in().await.unwrap() else {
                panic!("expected a cookie");
            };
            assert_eq!(got.expose(), COOKIE);
            assert!(!format!("{:?}", SignIn::Cookie(got)).contains(COOKIE));
        } else {
            let window = host.open_as(account, &cookie, PAGE).await.unwrap();
            assert!(!format!("{window:?} {host:?}").contains(COOKIE));
            window.close().await;
        }
        let seen = fs::read_to_string(stubs.path(mode).with_extension("seen")).unwrap();
        assert!(!seen.contains(COOKIE), "{mode}");
        assert!(seen.contains(&format!("{RERUN}=1")), "{mode}");
        assert!(!seen.to_ascii_uppercase().contains("WEBVIEW2_"), "{mode}");
    }

    let host = stubs.host("ready-then-silent");
    let mut window = host.open_as(account, &cookie, PAGE).await.unwrap();
    assert_eq!(window.closed().await, Err(BrowserError::HelperHung));
    assert_eq!(window.closed().await, Err(BrowserError::HelperHung));
    stubs.assert_gone("ready-then-silent").await;

    let host = stubs.host("ready-then-exits");
    let mut window = host.open_as(account, &cookie, PAGE).await.unwrap();
    assert_eq!(
        window.closed().await,
        Err(BrowserError::HelperExited { code: Some(9) })
    );

    // Dropping the handle closes the window, and so does cancelling a sign-in.
    let closed = stubs.path("obeys").with_extension("closed");
    fs::remove_file(&closed).unwrap();
    let window = stubs.host("obeys").open_as(account, &cookie, PAGE).await;
    drop(window.unwrap());
    stubs.assert_gone("obeys").await;
    assert!(closed.exists());

    fs::remove_file(&closed).unwrap();
    // The stub never speaks after `Ready`, so the silence limit is set out of
    // the way. The wait is longer than the startup limit.
    let host = stubs
        .host("obeys")
        .with_timeouts(Duration::from_secs(10), Duration::from_secs(60));
    assert!(
        timeout(Duration::from_secs(12), host.sign_in())
            .await
            .is_err(),
        "signing in has no time limit"
    );
    stubs.assert_gone("obeys").await;
    assert!(closed.exists());
    println!("helper process tests passed");
}
