//! Real WebView2 windows against a local TLS server.
//!
//! The helper is a copy of this binary named `window-helper-<port>`. It sends
//! every host name to 127.0.0.1, so `www.roblox.com` here is the local server
//! and nothing reaches the network. Before doing anything else it loads a name
//! that only resolves if that redirection works.
//!
//! Needs the WebView2 Runtime and an interactive desktop. They have not been
//! run without one; expect them to fail there, at the latest on a time limit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    imp::main();
}

#[cfg(windows)]
mod imp {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use std::{env, fs};

    use ram_browser::helper::{Options, run};
    use ram_browser::{BrowserError, BrowserHost, SignIn};
    use ram_core::{AccountId, SecretString};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::{sleep, timeout};
    use tokio_rustls::TlsAcceptor;
    use tokio_rustls::rustls::ServerConfig;
    use tokio_rustls::rustls::crypto::ring;
    use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

    pub fn main() {
        let exe = env::current_exe().unwrap();
        let name = exe.file_stem().unwrap().to_string_lossy().into_owned();
        if let Some(mode) = name.strip_prefix("window-helper-") {
            return helper(mode, &exe);
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            timeout(Duration::from_secs(240), tests())
                .await
                .expect("the window tests hung");
        });
    }

    fn helper(mode: &str, exe: &Path) {
        let (port, runtime_folder) = match mode.strip_suffix("-noruntime") {
            Some(port) => (port, Some(exe.with_file_name("no-runtime-here"))),
            None => (mode, None),
        };
        let port: u16 = port.parse().unwrap();
        run(Options {
            browser_arguments: format!(
                "--host-resolver-rules=\"MAP * 127.0.0.1:{port}\" --no-proxy-server \
                 --ignore-certificate-errors"
            ),
            runtime_folder,
            probe: Some("https://probe.test/".to_owned()),
        });
    }

    #[derive(Clone)]
    struct Hit {
        host: String,
        path: String,
        cookies: String,
    }

    #[derive(Default)]
    struct Site {
        hits: Mutex<Vec<Hit>>,
        /// Script run by `/login`, and whether it sets the session cookie.
        login: Mutex<(&'static str, bool)>,
        /// The page of `/login` when it is a form, and where else it is served.
        form: Mutex<Option<String>>,
        /// Where `www.roblox.com/login` sends the window instead.
        away: Mutex<Option<&'static str>>,
    }

    impl Site {
        fn hits(&self) -> Vec<Hit> {
            self.hits.lock().unwrap().clone()
        }

        fn find(&self, path: &str) -> Vec<Hit> {
            let mut hits = self.hits();
            hits.retain(|hit| hit.path == path);
            hits
        }

        async fn wait_for(&self, path: &str) -> Hit {
            for _ in 0..300 {
                if let Some(hit) = self.find(path).pop() {
                    return hit;
                }
                sleep(Duration::from_millis(100)).await;
            }
            let seen: Vec<_> = self.hits().into_iter().map(|h| h.path).collect();
            panic!("no request for {path}; saw {seen:?}");
        }

        fn respond(&self, host: &str, path: &str) -> String {
            let away = *self.away.lock().unwrap();
            if let Some(away) = away
                && host == "www.roblox.com"
                && path == "/login"
            {
                return format!(
                    "HTTP/1.1 302 Found\r\nLocation: {away}\r\nContent-Length: 0\r\n\
                     Connection: close\r\n\r\n"
                );
            }
            let page = |script: &str, headers: &str| {
                let body = format!("<!doctype html><title>t</title><script>{script}</script>");
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Cache-Control: no-store\r\n{headers}Connection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            let form = self.form.lock().unwrap().clone();
            match path {
                "/login" | "/other" if form.is_some() => {
                    let body = form.unwrap_or_default();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                }
                "/login" => {
                    let (script, sets_cookie) = *self.login.lock().unwrap();
                    let cookie = if sets_cookie {
                        "Set-Cookie: .ROBLOSECURITY=FAKE-COOKIE-1; Domain=.roblox.com; Path=/; \
                         Secure; HttpOnly; Max-Age=3600\r\n"
                    } else {
                        ""
                    };
                    page(script, cookie)
                }
                "/mark" => page("", "Set-Cookie: mark=a; Path=/; Secure; Max-Age=3600\r\n"),
                "/reissue" => page(
                    "navigator.geolocation.getCurrentPosition(() => fetch('/located'),
                       (error) => fetch('/location-error-' + error.code));",
                    "Set-Cookie: .ROBLOSECURITY=FAKE-COOKIE-2; Domain=.roblox.com; Path=/; \
                     Secure; HttpOnly; Max-Age=3600\r\n",
                ),
                "/redirect" => {
                    "HTTP/1.1 302 Found\r\nLocation: https://redirected.evil.example/\r\n\
                                Content-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned()
                }
                // An unregistered scheme: were it not blocked, nothing would start.
                "/forbidden" => page(
                    "const at = (ms, f) => setTimeout(f, ms);
                     at(100, () => location = 'https://evil.example/top');
                     at(500, () => location = 'https://roblox.com.evil.example/top');
                     at(900, () => location = 'https://www.roblox.com@evil.example/top');
                     at(1100, () => location = 'https://evil.example/fragment#x');
                     at(1300, () => location = 'ram-browser-test:x');
                     at(1500, () => {
                       const form = document.createElement('form');
                       form.method = 'post';
                       form.action = 'https://evil.example/post';
                       document.documentElement.append(form);
                       form.submit();
                     });
                     at(1700, () => window.open('https://evil.example/popup'));
                     at(2100, () => window.open('ram-browser-test:y'));
                     at(2500, () => {
                       const popup = window.open('https://www.roblox.com/popup');
                       setInterval(() => popup.closed && fetch('/popup-closed'), 200);
                     });
                     at(3500, () => location = 'https://www.roblox.com/redirect');
                     at(4500, () => fetch('/done'));",
                    "",
                ),
                "/popup" => page(
                    "if (window.opener) fetch('/popup-has-opener').then(() => window.close())",
                    "",
                ),
                _ => page("", ""),
            }
        }
    }

    async fn serve(site: Arc<Site>) -> u16 {
        let key = rcgen::generate_simple_self_signed(vec!["www.roblox.com".to_owned()]).unwrap();
        // Deprecated for lacking post-quantum keys, which a loopback test can do without.
        #[allow(deprecated)]
        let provider = ring::default_provider();
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![key.cert.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.signing_key.serialize_der())),
            )
            .unwrap();
        let tls = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(connection(stream, tls.clone(), site.clone()));
            }
        });
        port
    }

    async fn connection(stream: TcpStream, tls: TlsAcceptor, site: Arc<Site>) {
        let Ok(mut stream) = tls.accept(stream).await else {
            return;
        };
        let mut head = Vec::new();
        let mut part = [0; 4096];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut part).await {
                Ok(n) if n > 0 && head.len() < 65536 => head.extend_from_slice(&part[..n]),
                _ => return,
            }
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let header = |name: &str| {
            head.lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map_or_else(String::new, |(_, value)| value.trim().to_owned())
        };
        let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
        let reply = site.respond(&header("host"), &path);
        site.hits.lock().unwrap().push(Hit {
            host: header("host"),
            path,
            cookies: header("cookie"),
        });
        let _ = stream.write_all(reply.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    fn copy_helper(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(format!("window-helper-{name}.exe"));
        fs::copy(env::current_exe().unwrap(), &path).unwrap();
        path
    }

    /// Whether a cookie database below `folder` holds `text`. Names are stored
    /// in the clear there, values are not.
    fn mentions(folder: &Path, text: &[u8]) -> bool {
        fs::read_dir(folder).unwrap().flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                return mentions(&path, text);
            }
            let name = entry.file_name();
            name.to_string_lossy().starts_with("Cookies")
                && fs::read(&path)
                    .unwrap()
                    .windows(text.len())
                    .any(|part| part == text)
        })
    }

    async fn sign_in(host: &BrowserHost) -> SignIn {
        timeout(Duration::from_secs(60), host.sign_in())
            .await
            .expect("sign-in did not finish")
            .unwrap()
    }

    /// Closes the helper's window as a user would. A page cannot do it: the
    /// browser ignores `window.close()` once a window has history.
    async fn close_window(helper: &Path) {
        let name = helper.file_stem().unwrap().to_string_lossy();
        let script = format!(
            "foreach ($i in 1..100) {{ $p = Get-Process -Name '{name}' -ErrorAction SilentlyContinue \
             | Where-Object MainWindowHandle -ne 0; if ($p) {{ if ($p.CloseMainWindow()) {{ exit 0 }} }}; \
             Start-Sleep -Milliseconds 100 }}; exit 1"
        );
        let status = tokio::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .status()
            .await
            .unwrap();
        assert!(status.success(), "no window to close");
    }

    /// Signs in, and closes the window once the page has been asked for.
    async fn sign_in_and_close(host: &BrowserHost, helper: &Path, site: &Site) -> SignIn {
        site.hits.lock().unwrap().clear();
        let (result, ()) = tokio::join!(sign_in(host), async {
            site.wait_for("/login").await;
            close_window(helper).await;
        });
        result
    }

    /// A stand-in for the sign-in form. It reports what its fields hold, and
    /// anything that submits or presses.
    const FORM: &str = r#"<!doctype html><title>t</title>
<form action="/submitted" method="post">
<input id="login-username"><input id="login-password" type="password">
<button id="login-button" type="submit">Log In</button></form>
<script>
const hex = (v) => Array.from(new TextEncoder().encode(v), (b) => b.toString(16).padStart(2, "0")).join("");
const [name, password] = ["login-username", "login-password"].map((id) => document.getElementById(id));
document.forms[0].addEventListener("submit", () => fetch("/submit-event"));
document.querySelector("button").addEventListener("click", () => fetch("/clicked"));
const report = setInterval(() => {
  if (!name.value || !password.value) return;
  clearInterval(report);
  setTimeout(() => fetch(`/filled/${hex(name.value)}/${hex(password.value)}/${window.broke ?? "no"}`), 500);
}, 100);
fetch("/loaded");
</script>"#;

    /// Signs in with `password` typed, until `page` is done with the window.
    /// Returns how often the fields were reported missing.
    async fn filled_sign_in(
        host: &BrowserHost,
        helper: &Path,
        site: &Site,
        password: &SecretString,
        page: impl Future<Output = ()>,
    ) -> usize {
        site.hits.lock().unwrap().clear();
        let missed = AtomicUsize::new(0);
        let window = host.sign_in_filled("zz_alpha", password, || {
            missed.fetch_add(1, Ordering::SeqCst);
        });
        let (ended, ()) = tokio::join!(timeout(Duration::from_secs(60), window), async {
            page.await;
            close_window(helper).await;
        });
        let ended = ended.expect("sign-in did not finish").unwrap();
        assert!(matches!(ended, SignIn::Closed), "{ended:?}");
        missed.load(Ordering::SeqCst)
    }

    fn sent(site: &Site, start: &str) -> Vec<String> {
        let paths = site.hits().into_iter().map(|h| h.path);
        paths.filter(|p| p.starts_with(start)).collect()
    }

    async fn fills(site: &Site, host: &BrowserHost, helper: &Path) {
        let hex = |text: &str| text.bytes().map(|b| format!("{b:02x}")).collect::<String>();
        // Would run if it were ever read as script or markup.
        let hostile = "\"');window.broke='yes';//\\\" </script>\u{2028}`${window.broke='yes'}`\\";
        *site.form.lock().unwrap() = Some(FORM.to_owned());

        let password = SecretString::from(hostile);
        filled_sign_in(host, helper, site, &password, async {
            for _ in 0..300 {
                if !sent(site, "/filled/").is_empty() {
                    break;
                }
                sleep(Duration::from_millis(100)).await;
            }
            sleep(Duration::from_secs(1)).await;
        })
        .await;
        let expected = format!("/filled/{}/{}/no", hex("zz_alpha"), hex(hostile));
        assert_eq!(sent(site, "/filled/"), [expected]);
        for path in ["/submitted", "/submit-event", "/clicked"] {
            assert!(site.find(path).is_empty(), "{path}");
        }
        println!("ok: the sign-in fields are filled and nothing is submitted");

        for away in [
            "https://web.roblox.com/login",
            "https://roblox.com/login",
            "https://www.roblox.com/other",
        ] {
            *site.away.lock().unwrap() = Some(away);
            filled_sign_in(host, helper, site, &password, async {
                site.wait_for("/loaded").await;
                sleep(Duration::from_secs(3)).await;
            })
            .await;
            assert!(sent(site, "/filled/").is_empty(), "filled on {away}");
        }
        *site.away.lock().unwrap() = None;
        println!("ok: nothing is filled on another host or path");

        *site.form.lock().unwrap() = None;
        *site.login.lock().unwrap() = ("", false);
        let missed = filled_sign_in(host, helper, site, &password, async {
            sleep(Duration::from_secs(25)).await;
        })
        .await;
        assert_eq!(missed, 1);
        println!("ok: missing fields are reported");
    }

    async fn tests() {
        let site = Arc::new(Site::default());
        let port = serve(site.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let profiles = dir.path().join("profiles");
        let helper = copy_helper(dir.path(), &port.to_string());
        let host = BrowserHost::new(&profiles, Some(helper.clone()));

        // A cookie the page sets as HttpOnly is read back.
        *site.login.lock().unwrap() = ("", true);
        let SignIn::Cookie(cookie) = sign_in(&host).await else {
            panic!("the window closed without a cookie");
        };
        assert_eq!(cookie.expose(), "FAKE-COOKIE-1");
        assert_eq!(site.find("/login")[0].host, "www.roblox.com");
        println!("ok: HttpOnly cookie read back after sign-in");

        // The next sign-in is not signed in, and closing the window is reported.
        *site.login.lock().unwrap() = ("", false);
        let closed = sign_in_and_close(&host, &helper, &site).await;
        assert!(matches!(closed, SignIn::Closed), "{closed:?}");
        assert_eq!(site.find("/login")[0].cookies, "");
        println!("ok: sign-in profile left signed out; a closed window is reported");

        // Cancelling a sign-in closes its window and frees the profile.
        site.hits.lock().unwrap().clear();
        tokio::select! {
            result = host.sign_in() => panic!("ended early: {result:?}"),
            _ = site.wait_for("/login") => {}
        }
        // The dropped window takes a moment to go.
        let mut freed = false;
        for _ in 0..100 {
            sleep(Duration::from_millis(100)).await;
            site.hits.lock().unwrap().clear();
            tokio::select! {
                result = host.sign_in() => {
                    assert!(matches!(result, Err(BrowserError::ProfileInUse)), "{result:?}");
                }
                _ = site.wait_for("/login") => freed = true,
            }
            if freed {
                break;
            }
        }
        assert!(freed, "the profile stayed in use");
        println!("ok: a cancelled sign-in frees the profile");

        // Our cookie goes with the very first request.
        let (a, b) = (AccountId::random(), AccountId::random());
        let cookie_a = SecretString::from("FAKE-COOKIE-A");
        let cookie_b = SecretString::from("FAKE-COOKIE-B");
        let window_a = host
            .open_as(a, &cookie_a, "https://www.roblox.com/mark")
            .await
            .unwrap();
        let first = site.wait_for("/mark").await;
        assert_eq!(first.cookies, ".ROBLOSECURITY=FAKE-COOKIE-A");
        println!("ok: the first navigation carries the cookie");

        let busy = host
            .open_as(a, &cookie_a, "https://www.roblox.com/home")
            .await;
        assert_eq!(busy.unwrap_err(), BrowserError::ProfileInUse);
        assert_eq!(
            host.delete_profile(a).await,
            Err(BrowserError::ProfileInUse)
        );
        println!("ok: an open profile is not opened or deleted again");

        // Another account sees none of the first one's cookies.
        sleep(Duration::from_secs(1)).await;
        let window_b = host
            .open_as(b, &cookie_b, "https://www.roblox.com/b")
            .await
            .unwrap();
        let other = site.wait_for("/b").await;
        assert_eq!(other.cookies, ".ROBLOSECURITY=FAKE-COOKIE-B");
        window_b.close().await;
        window_a.close().await;
        let window_a = host
            .open_as(a, &cookie_a, "https://www.roblox.com/a-again")
            .await
            .unwrap();
        let again = site.wait_for("/a-again").await;
        assert!(again.cookies.contains("mark=a"), "{}", again.cookies);
        window_a.close().await;
        println!("ok: profiles are separate and persist");

        // A session cookie that Roblox reissues with an expiry is not left in
        // the profile, and a page is refused the location without a question.
        let window = host
            .open_as(a, &cookie_a, "https://www.roblox.com/reissue")
            .await
            .unwrap();
        site.wait_for("/location-error-1").await;
        window.close().await;
        let profile = profiles.join(a.to_string());
        assert!(mentions(&profile, b"www.roblox.com"), "no cookie file read");
        assert!(
            !mentions(&profile, b".ROBLOSECURITY"),
            "cookie left on disk"
        );
        println!("ok: a reissued session cookie is not kept; permissions are refused");

        // Forbidden navigations and windows never make a request.
        site.hits.lock().unwrap().clear();
        let window = host
            .open_as(b, &cookie_b, "https://www.roblox.com/forbidden")
            .await
            .unwrap();
        site.wait_for("/done").await;
        // The runtime makes requests of its own, which also land here, so look
        // for the hosts the page tried.
        for hit in site.hits() {
            let host = &hit.host;
            assert!(!host.contains("evil"), "reached {host}{}", hit.path);
        }
        assert_eq!(site.find("/popup").len(), 1);
        assert_eq!(site.find("/popup-has-opener").len(), 1);
        assert_eq!(site.find("/redirect").len(), 1);
        assert!(!site.find("/popup-closed").is_empty());
        window.close().await;
        println!("ok: forbidden navigations, redirects and new windows are blocked");

        host.delete_profile(a).await.unwrap();
        assert!(!profiles.join(a.to_string()).exists());
        assert!(profiles.join(b.to_string()).exists());
        println!("ok: a closed profile is deleted");

        fills(&site, &host, &helper).await;

        let none = copy_helper(dir.path(), &format!("{port}-noruntime"));
        let result = BrowserHost::new(&profiles, Some(none)).sign_in().await;
        assert_eq!(result.unwrap_err(), BrowserError::RuntimeMissing);
        println!("ok: a missing runtime is reported");

        // Browser processes can hold their files a moment longer.
        sleep(Duration::from_secs(2)).await;
    }
}
