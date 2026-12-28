use std::path::Path;
use std::sync::Arc;

use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockLauncher, MockProcesses};
use ram_core::roblox::GameServer;
use ram_core::settings::{ApiScope, Session, SessionEntry};
use ram_core::traits::{ImportPreview, LegacyImporter, VaultKey};
use ram_core::{AccountId, JobId, JoinTarget, PlaceId, PrivateCode, SecretString, VaultError};
use ram_engine::{ClientParts, Engine, Store};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use uuid::Uuid;

use super::*;

mod chaos;
mod done;

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

const ALL: [ApiScope; 6] = [
    ApiScope::ReadAccounts,
    ApiScope::EditAccounts,
    ApiScope::Launch,
    ApiScope::AccountActions,
    ApiScope::ImportAccounts,
    ApiScope::ReadCookies,
];

const JOB: &str = "11111111-2222-3333-4444-555555555555";

struct Rig {
    engine: Arc<Engine>,
    api: Arc<MockApi>,
    launcher: Arc<MockLauncher>,
    server: Option<Handle>,
    token: String,
    first: AccountId,
    session: Uuid,
    folder: tempfile::TempDir,
}

struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Answer {
    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

struct Ask<'a> {
    method: &'a str,
    path: &'a str,
    body: &'a str,
}

async fn engine_with_accounts() -> (
    Arc<Engine>,
    Arc<MockApi>,
    Arc<MockLauncher>,
    tempfile::TempDir,
) {
    let api = MockApi::default()
        .with_user("FAKE-COOKIE-1", 1, "fake_one")
        .with_user("FAKE-COOKIE-2", 2, "fake_two")
        .with_user("FAKE-COOKIE-3", 3, "fake_three");
    api.servers.lock().unwrap().push(GameServer {
        job: JobId(Uuid::parse_str(JOB).unwrap()),
        playing: 1,
        max_players: 10,
        ping_ms: None,
        fps: None,
        player_tokens: Vec::new(),
    });
    let api = Arc::new(api);
    let launcher = Arc::new(MockLauncher::default());
    let folder = tempfile::tempdir().unwrap();
    let engine = Engine::with_clients(
        Store::new(Arc::new(MemoryVault::default())),
        api.clone(),
        Arc::new(NoImporter),
        ClientParts {
            launcher: launcher.clone(),
            guard: Arc::new(MockGuard::default()),
            processes: Arc::new(MockProcesses::default()),
            log_folder: folder.path().to_owned(),
        },
    );
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    (engine, api, launcher, folder)
}

impl Rig {
    async fn new() -> Self {
        Self::with_limits(Limits::default()).await
    }

    async fn with_limits(limits: Limits) -> Self {
        let (engine, api, launcher, folder) = engine_with_accounts().await;
        let first = engine.add_by_cookie("FAKE-COOKIE-1".into()).await.unwrap();
        engine.add_by_cookie("FAKE-COOKIE-2".into()).await.unwrap();
        let private = JoinTarget::PrivateServer {
            place: PlaceId(1234),
            link_code: PrivateCode("FAKE-LINK".into()),
            access_code: Some(PrivateCode("FAKE-ACCESS".into())),
        };
        engine
            .edit_account(first, |a| {
                a.saved_target = Some(private.clone());
                a.fields.insert("note".into(), "kept".into());
            })
            .await
            .unwrap();
        let session = Session {
            id: Uuid::new_v4(),
            name: "Fake session".into(),
            entries: vec![SessionEntry {
                account: first,
                target: private,
                window: None,
                server: None,
            }],
            hotkey: None,
            pool: None,
            mode: Default::default(),
            rotation: Default::default(),
        };
        let id = session.id;
        engine.save_session(session).await.unwrap();
        let mut settings = engine.settings().unwrap();
        settings.api.enabled = true;
        settings.launch.delay = std::time::Duration::ZERO;
        settings.watch.scan_interval = std::time::Duration::from_secs(3600);
        engine.set_settings(settings).await.unwrap();
        let token = engine.renew_api_token().await.unwrap().expose().clone();
        let mut options = Options::new(0, folder.path().join("logs").join("api-audit.log"));
        options.limits = limits;
        let server = start(engine.clone(), options).await.unwrap();
        Self {
            engine,
            api,
            launcher,
            server: Some(server),
            token,
            first,
            session: id,
            folder,
        }
    }

    fn port(&self) -> u16 {
        self.server.as_ref().unwrap().address().port()
    }

    async fn settings(&self, scopes: &[ApiScope], legacy: bool) {
        let mut settings = self.engine.settings().unwrap();
        settings.api.scopes = scopes.to_vec();
        settings.api.legacy_routes = legacy;
        self.engine.set_settings(settings).await.unwrap();
    }

    async fn raw(&self, request: &[u8]) -> Answer {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port()))
            .await
            .unwrap();
        stream.write_all(request).await.unwrap();
        let mut bytes = Vec::new();
        // A reset after the reply is fine: the reply is already in `bytes`.
        let _ = stream.read_to_end(&mut bytes).await;
        let text = String::from_utf8(bytes).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head.split(' ').nth(1).map_or(0, |s| s.parse().unwrap());
        Answer {
            status,
            head: head.to_lowercase(),
            body: body.to_owned(),
        }
    }

    /// `headers` come after `Host` and `Content-Length`.
    async fn send(&self, ask: &Ask<'_>, headers: &str) -> Answer {
        let Ask { method, path, body } = ask;
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: {}\r\n{headers}\r\n{body}",
            self.port(),
            body.len()
        );
        self.raw(request.as_bytes()).await
    }

    fn bearer(&self) -> String {
        format!("Authorization: Bearer {}\r\n", self.token)
    }

    async fn call(&self, method: &str, path: &str, body: &str) -> Answer {
        self.send(&Ask { method, path, body }, &self.bearer()).await
    }

    fn audit(&self) -> Vec<serde_json::Value> {
        let path = self.folder.path().join("logs").join("api-audit.log");
        let text = std::fs::read_to_string(path).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// Opens the event stream and returns it once it is connected.
    async fn events(&self) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port()))
            .await
            .unwrap();
        let request = format!(
            "GET /v1/events HTTP/1.1\r\nHost: localhost:{}\r\n{}\r\n",
            self.port(),
            self.bearer()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        read_until(&mut stream, ": connected").await;
        stream
    }
}

async fn read_until(stream: &mut TcpStream, wanted: &str) -> String {
    let mut seen = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&seen);
        if text.contains(wanted) {
            return text.into_owned();
        }
        let read = stream.read(&mut buffer).await.unwrap();
        assert!(read > 0, "closed before {wanted:?}: {text}");
        seen.extend_from_slice(&buffer[..read]);
    }
}

/// Every route with the scope it needs and its status once allowed.
fn routes(rig: &Rig) -> Vec<(&'static str, String, String, Option<ApiScope>, u16)> {
    use ApiScope::{
        AccountActions as Act, EditAccounts as Edit, ImportAccounts as Import, Launch,
        ReadAccounts as Read, ReadCookies as Cookies,
    };
    let id = rig.first;
    let session = rig.session;
    let account = format!(r#""account":"{id}""#);
    let mut all = Vec::new();
    let mut add = |method, path: String, body: &str, scope, status| {
        all.push((method, path, body.to_owned(), scope, status));
    };
    add("GET", "/v1/accounts".into(), "", Some(Read), 200);
    add("GET", "/v1/status".into(), "", Some(Read), 200);
    add("GET", format!("/v1/accounts/{id}"), "", Some(Read), 200);
    let edit = r#"{"alias":"New","fields":{"a":"b","note":null}}"#;
    add("PATCH", format!("/v1/accounts/{id}"), edit, Some(Edit), 200);
    let done = r#"{"done":true}"#;
    add(
        "POST",
        format!("/v1/accounts/{id}/done"),
        done,
        Some(Edit),
        200,
    );
    add(
        "POST",
        format!("/v1/accounts/{id}/cookie"),
        "",
        Some(Cookies),
        200,
    );
    add(
        "GET",
        format!("/v1/accounts/{id}/blocked"),
        "",
        Some(Act),
        200,
    );
    let user = r#"{"user_id":7}"#;
    add(
        "POST",
        format!("/v1/accounts/{id}/block"),
        user,
        Some(Act),
        200,
    );
    add(
        "POST",
        format!("/v1/accounts/{id}/unblock"),
        user,
        Some(Act),
        200,
    );
    let import = r#"{"cookie":"FAKE-COOKIE-3"}"#;
    add("POST", "/v1/import".into(), import, Some(Import), 200);
    let launch = format!(r#"{{{account},"place":1234}}"#);
    add("POST", "/v1/launch".into(), &launch, Some(Launch), 200);
    let follow = format!(r#"{{{account},"username":"fake_two"}}"#);
    add("POST", "/v1/follow".into(), &follow, Some(Launch), 200);
    add(
        "POST",
        "/v1/queue".into(),
        r#"{"action":"pause"}"#,
        Some(Launch),
        200,
    );
    add("GET", "/v1/clients".into(), "", Some(Read), 200);
    let close = r#"{"pid":4,"started":1}"#;
    add("POST", "/v1/clients/close".into(), close, Some(Launch), 404);
    add("GET", "/v1/sessions".into(), "", Some(Read), 200);
    add(
        "POST",
        format!("/v1/sessions/{session}/start"),
        "",
        Some(Launch),
        200,
    );

    let old = [
        ("GET", "Running", "", "", None),
        ("GET", "favicon.ico", "", "", None),
        ("GET", "GetAccounts", "", "", Some(Read)),
        ("GET", "GetAccountsJson", "", "", Some(Read)),
        ("POST", "ImportCookie", "", "FAKE-COOKIE-3", Some(Import)),
        ("POST", "GetCookie", "Account=fake_one", "", Some(Cookies)),
        (
            "POST",
            "LaunchAccount",
            "Account=fake_one&PlaceId=1234",
            "",
            Some(Launch),
        ),
        (
            "POST",
            "FollowUser",
            "Account=1&Username=fake_two",
            "",
            Some(Launch),
        ),
        ("GET", "GetAlias", "Account=fake_one", "", Some(Read)),
        ("GET", "GetDescription", "Account=fake_one", "", Some(Read)),
        (
            "POST",
            "BlockUser",
            "Account=fake_one&UserId=7",
            "",
            Some(Act),
        ),
        (
            "POST",
            "UnblockUser",
            "Account=fake_one&UserId=7",
            "",
            Some(Act),
        ),
        ("GET", "GetBlockedList", "Account=fake_one", "", Some(Act)),
        ("POST", "UnblockEveryone", "Account=fake_one", "", Some(Act)),
        (
            "POST",
            "SetServer",
            "Account=fake_one&PlaceId=1234&JobId=11111111-2222-3333-4444-555555555555",
            "",
            Some(Act),
        ),
        (
            "POST",
            "SetRecommendedServer",
            "Account=fake_one&PlaceId=1234",
            "",
            Some(Act),
        ),
        (
            "GET",
            "GetField",
            "Account=fake_one&Field=note",
            "",
            Some(Read),
        ),
        (
            "POST",
            "SetField",
            "Account=fake_one&Field=x&Value=y",
            "",
            Some(Edit),
        ),
        (
            "POST",
            "RemoveField",
            "Account=fake_one&Field=x",
            "",
            Some(Edit),
        ),
        (
            "POST",
            "SetAlias",
            "Account=fake_one",
            "Old alias",
            Some(Edit),
        ),
        (
            "POST",
            "SetDescription",
            "Account=fake_one",
            "Old text",
            Some(Edit),
        ),
        (
            "POST",
            "AppendDescription",
            "Account=fake_one",
            " more",
            Some(Edit),
        ),
    ];
    for (method, name, query, body, scope) in old {
        add(method, format!("/{name}?{query}"), body, scope, 200);
        add(method, format!("/v2/{name}?{query}"), body, scope, 200);
    }
    all
}

#[tokio::test]
async fn every_route_needs_the_token_and_its_scope() {
    let rig = Rig::new().await;
    let mut wrong = rig.token.clone();
    wrong.pop();
    wrong.push('!');
    for (method, path, body, scope, status) in routes(&rig) {
        let ask = Ask {
            method,
            path: &path,
            body: &body,
        };
        rig.settings(&ALL, true).await;
        let none = rig.send(&ask, "").await;
        assert_eq!(none.status, 401, "{path} without token: {}", none.body);
        assert!(none.head.contains("www-authenticate: bearer"), "{path}");
        for headers in [
            format!("Authorization: Bearer {wrong}\r\n"),
            format!("Authorization: Bearer {}x\r\n", rig.token),
            format!("Authorization: {}\r\n", rig.token),
        ] {
            let answer = rig.send(&ask, &headers).await;
            assert_eq!(answer.status, 401, "{path} with {headers}");
        }
        if let Some(scope) = scope {
            let others: Vec<_> = ALL.into_iter().filter(|s| *s != scope).collect();
            rig.settings(&others, true).await;
            let refused = rig.send(&ask, &rig.bearer()).await;
            assert_eq!(refused.status, 403, "{path}: {}", refused.body);
            let name = serve::scope_name(scope);
            assert!(refused.body.contains(name), "{path}: {}", refused.body);
        }
        rig.settings(scope.as_slice(), true).await;
        let allowed = rig.send(&ask, &rig.bearer()).await;
        assert_eq!(allowed.status, status, "{method} {path}: {}", allowed.body);
        assert!(!allowed.head.contains("access-control"), "{path}");
    }
}

/// The stream stays open, so it is not in the table of `routes`.
#[tokio::test]
async fn the_event_stream_needs_the_token_and_its_scope() {
    let rig = Rig::new().await;
    rig.settings(&ALL, false).await;
    let ask = Ask {
        method: "GET",
        path: "/v1/events",
        body: "",
    };
    assert_eq!(rig.send(&ask, "").await.status, 401);
    let wrong = "Authorization: Bearer FAKE-TOKEN\r\n";
    assert_eq!(rig.send(&ask, wrong).await.status, 401);
    let others: Vec<_> = ALL
        .into_iter()
        .filter(|s| *s != ApiScope::ReadAccounts)
        .collect();
    rig.settings(&others, false).await;
    let refused = rig.send(&ask, &rig.bearer()).await;
    assert_eq!(refused.status, 403);
    assert!(refused.body.contains("read_accounts"), "{}", refused.body);
    rig.settings(&[ApiScope::ReadAccounts], false).await;
    let _open = rig.events().await;
}

#[tokio::test]
async fn unknown_routes_need_the_token_too() {
    let rig = Rig::new().await;
    for path in ["/nothing", "/v1/nothing", "/GetCSRFToken?Account=fake_one"] {
        let ask = Ask {
            method: "GET",
            path,
            body: "",
        };
        assert_eq!(rig.send(&ask, "").await.status, 401, "{path}");
    }
    rig.settings(&ALL, true).await;
    for path in [
        "/nothing",
        "/v1/nothing",
        "/GetCSRFToken?Account=fake_one",
        "/v2/SetAvatar?Account=fake_one",
    ] {
        assert_eq!(rig.call("GET", path, "").await.status, 404, "{path}");
    }
    assert_eq!(rig.call("GET", "/v1/launch", "").await.status, 405);
}

#[tokio::test]
async fn foreign_hosts_and_browsers_are_refused() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    let port = rig.port();
    let bearer = rig.bearer();
    let with_host =
        |hosts: String| format!("GET /v1/accounts HTTP/1.1\r\n{hosts}{bearer}\r\n").into_bytes();
    for host in [
        format!("Host: evil.example:{port}\r\n"),
        format!("Host: 127.0.0.1.evil.example:{port}\r\n"),
        "Host: 127.0.0.1\r\n".to_owned(),
        format!("Host: 127.0.0.1:{}\r\n", port.wrapping_add(1)),
        format!("Host: 127.0.0.1:{port}\r\nHost: evil.example\r\n"),
        String::new(),
    ] {
        let answer = rig.raw(&with_host(host.clone())).await;
        assert_eq!(answer.status, 403, "{host:?}: {}", answer.body);
        assert!(answer.body.contains("bad_host"));
    }
    for host in ["localhost", "LocalHost", "[::1]"] {
        let answer = rig
            .raw(&with_host(format!("Host: {host}:{port}\r\n")))
            .await;
        assert_eq!(answer.status, 200, "{host}");
    }
    let absolute = format!(
        "GET http://evil.example/v1/accounts HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{bearer}\r\n"
    );
    assert_eq!(rig.raw(absolute.as_bytes()).await.status, 403);
    for origin in ["http://evil.example", "null", "http://localhost"] {
        let ask = Ask {
            method: "GET",
            path: "/v1/accounts",
            body: "",
        };
        let headers = format!("{bearer}Origin: {origin}\r\n");
        let answer = rig.send(&ask, &headers).await;
        assert_eq!(answer.status, 403, "{origin}");
        assert!(!answer.head.contains("access-control"));
    }
}

#[tokio::test]
async fn a_token_in_the_address_is_ignored() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    for name in ["token", "access_token", "Password", "Authorization"] {
        let path = format!("/v1/accounts?{name}={}", rig.token);
        let ask = Ask {
            method: "GET",
            path: &path,
            body: "",
        };
        assert_eq!(rig.send(&ask, "").await.status, 401, "{name}");
    }
}

#[tokio::test]
async fn oversized_and_broken_bodies_are_refused_without_being_repeated() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    let large = "x".repeat(70_000);
    for path in ["/v1/import", "/ImportCookie"] {
        // Only the head is sent: the length alone is refused.
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{}Content-Length: {}\r\n\r\n",
            rig.port(),
            rig.bearer(),
            large.len()
        );
        assert_eq!(rig.raw(request.as_bytes()).await.status, 413, "{path}");
    }
    let chunked = format!(
        "POST /v1/import HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{}Transfer-Encoding: chunked\r\n\r\n11170\r\n{large}\r\n0\r\n\r\n",
        rig.port(),
        rig.bearer()
    );
    assert_eq!(rig.raw(chunked.as_bytes()).await.status, 413);
    for body in [
        r#"{"cookie":FAKE-SECRET}"#,
        r#"{"cookie":"x","FAKE-SECRET":1}"#,
    ] {
        let answer = rig.call("POST", "/v1/import", body).await;
        assert_eq!(answer.status, 400);
        assert!(!answer.body.contains("FAKE"), "{}", answer.body);
    }
    let dead = rig
        .call("POST", "/v1/import", r#"{"cookie":"FAKE-DEAD"}"#)
        .await;
    assert_eq!(dead.status, 409);
    assert!(!dead.body.contains("FAKE"));
    let query = rig
        .call("POST", "/ImportCookie?Cookie=FAKE-COOKIE-3", "")
        .await;
    assert_eq!(query.status, 400);
    assert_eq!(rig.engine.accounts().unwrap().len(), 2);
}

#[tokio::test]
async fn lists_and_events_hold_no_cookie_or_private_code() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    let mut events = rig.events().await;
    let paths = [
        "/v1/accounts".to_owned(),
        format!("/v1/accounts/{}", rig.first),
        "/v1/sessions".to_owned(),
        "/v1/clients".to_owned(),
        "/GetAccounts".to_owned(),
        "/GetAccountsJson?IncludeCookies=true".to_owned(),
        "/v2/GetAccountsJson?IncludeCookies=true".to_owned(),
    ];
    for path in paths {
        let answer = rig.call("GET", &path, "").await;
        assert_eq!(answer.status, 200, "{path}");
        for secret in ["FAKE-COOKIE", "FAKE-LINK", "FAKE-ACCESS", &rig.token] {
            assert!(!answer.body.contains(secret), "{path}: {}", answer.body);
        }
    }
    rig.call("POST", "/v1/import", r#"{"cookie":"FAKE-COOKIE-3"}"#)
        .await;
    let launch = format!(r#"{{"account":"{}","place":1234}}"#, rig.first);
    rig.call("POST", "/v1/launch", &launch).await;
    let seen = read_until(&mut events, r#""stage":"started""#).await;
    assert!(seen.contains("data_changed"), "{seen}");
    assert!(!seen.contains("FAKE-"), "{seen}");
}

#[tokio::test]
async fn the_cookie_route_is_off_by_default_and_audited() {
    let rig = Rig::new().await;
    let settings = rig.engine.settings().unwrap();
    assert!(settings.api.scopes.is_empty());
    let id = rig.first;
    let path = format!("/v1/accounts/{id}/cookie");
    let refused = rig.call("POST", &path, "").await;
    assert_eq!(refused.status, 403);
    assert!(!refused.body.contains("FAKE"));
    let ask = Ask {
        method: "POST",
        path: &path,
        body: "",
    };
    assert_eq!(rig.send(&ask, "").await.status, 401);

    rig.settings(&[ApiScope::ReadCookies], true).await;
    let allowed = rig.call("POST", &path, "").await;
    assert_eq!(allowed.json()["cookie"], "FAKE-COOKIE-1");
    assert!(allowed.head.contains("cache-control: no-store"));
    let old = rig.call("POST", "/GetCookie?Account=fake_one", "").await;
    assert_eq!(old.body, "FAKE-COOKIE-1");
    assert_eq!(
        rig.call("GET", "/GetCookie?Account=fake_one", "")
            .await
            .status,
        405
    );
    rig.settings(&[ApiScope::ReadAccounts], true).await;
    rig.call("GET", "/GetAccountsJson?IncludeCookies=true", "")
        .await;

    let entries = rig.audit();
    let outcomes: Vec<_> = entries
        .iter()
        .map(|e| (e["outcome"].as_str().unwrap(), e["reason"].as_str()))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("refused", Some("missing_scope")),
            ("refused", Some("unauthorized")),
            ("allowed", None),
            ("allowed", None),
            ("refused", Some("method_not_allowed")),
            ("refused", Some("lists_hold_no_cookies")),
        ]
    );
    for entry in &entries[..5] {
        assert_eq!(entry["account"], id.to_string());
        assert!(entry["client"].as_str().unwrap().starts_with("127.0.0.1:"));
        assert!(entry["time"].as_str().unwrap().contains('T'));
    }
    let log = serde_json::to_string(&entries).unwrap();
    assert!(!log.contains("FAKE") && !log.contains(&rig.token));
}

#[tokio::test]
async fn a_removed_scope_or_token_takes_effect_at_once() {
    let rig = Rig::new().await;
    rig.settings(&[ApiScope::ReadAccounts], false).await;
    assert_eq!(rig.call("GET", "/v1/accounts", "").await.status, 200);
    let mut events = rig.events().await;
    rig.settings(&[], false).await;
    assert_eq!(rig.call("GET", "/v1/accounts", "").await.status, 403);
    let mut rest = String::new();
    events.read_to_string(&mut rest).await.unwrap();
    assert!(!rest.contains("data:"), "{rest}");

    rig.settings(&[ApiScope::ReadAccounts], false).await;
    rig.engine.renew_api_token().await.unwrap();
    assert_eq!(rig.call("GET", "/v1/accounts", "").await.status, 401);
}

#[tokio::test]
async fn old_routes_are_gone_while_switched_off() {
    let rig = Rig::new().await;
    rig.settings(&ALL, false).await;
    let old: Vec<_> = routes(&rig)
        .into_iter()
        .filter(|r| !r.1.starts_with("/v1/"))
        .collect();
    assert_eq!(old.len(), 44);
    for (method, path, body, ..) in old {
        let answer = rig.call(method, &path, &body).await;
        assert_eq!(answer.status, 404, "{path}");
        assert!(answer.json()["error"]["code"] == "not_found");
    }
    assert_eq!(rig.engine.accounts().unwrap().len(), 2);
    assert!(rig.launcher.launched.lock().unwrap().is_empty());
}

#[tokio::test]
async fn old_replies_keep_their_shapes() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    assert_eq!(rig.call("GET", "/Running", "").await.body, "true");
    assert_eq!(
        rig.call("GET", "/v2/Running", "").await.json(),
        serde_json::json!({"Success": true, "Message": "Suigin is running"})
    );
    assert_eq!(
        rig.call("GET", "/GetAccounts", "").await.body,
        "fake_one,fake_two"
    );
    // The original threw when no account matched.
    let empty = rig.call("GET", "/GetAccounts?Group=none", "").await;
    assert_eq!((empty.status, empty.body.as_str()), (200, ""));
    let list = rig.call("GET", "/GetAccountsJson", "").await.json();
    assert_eq!(list[0]["Username"], "fake_one");
    assert_eq!(list[0]["UserID"], 1);
    assert!(list[0]["Cookie"].is_null() && list[0]["CSRFToken"].is_null());
    let unknown = rig.call("GET", "/GetAlias?Account=nobody", "").await;
    assert_eq!(
        (unknown.status, unknown.body.as_str()),
        (400, "Invalid Account")
    );
    let place = rig
        .call("POST", "/LaunchAccount?Account=fake_one&PlaceId=x", "")
        .await;
    assert_eq!(place.body, "Invalid PlaceId");
    let bad = rig.call("POST", "/ImportCookie", "FAKE-DEAD").await;
    assert_eq!((bad.status, bad.body.as_str()), (400, "false"));
    let wrapped = rig
        .call("GET", "/v2/GetField?Account=fake_one&Field=note", "")
        .await;
    assert_eq!(wrapped.json()["Message"], "kept");
}

/// The original served some of these without the password or the permission.
#[tokio::test]
async fn old_defects_stay_gone() {
    let rig = Rig::new().await;
    rig.settings(&[], true).await;
    // It let a missing password through, and gave cookies to a wrong one.
    for path in [
        "/GetCookie?Account=fake_one",
        "/GetCookie?Account=fake_one&Password=wrong",
        "/GetAccountsJson?IncludeCookies=true&Password=wrong",
    ] {
        let ask = Ask {
            method: "POST",
            path,
            body: "",
        };
        let answer = rig.send(&ask, "").await;
        assert_eq!(answer.status, 401, "{path}");
        assert!(!answer.body.contains("FAKE"));
    }
    // Importing needs its permission. The original asked for none.
    let import = rig.call("POST", "/ImportCookie", "FAKE-COOKIE-3").await;
    assert_eq!(import.status, 403);
    assert_eq!(rig.engine.accounts().unwrap().len(), 2);
    // The original answered "not allowed" and wrote the description anyway.
    let edit = rig
        .call("POST", "/SetDescription?Account=fake_one", "changed")
        .await;
    assert_eq!(edit.status, 403);
    assert_eq!(rig.engine.accounts().unwrap()[0].description, "");
}

#[tokio::test]
async fn get_cookie_refuses_a_cookie_in_the_address() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    for path in [
        "/GetCookie?Account=fake_one&Cookie=FAKE-COOKIE-3",
        "/v2/GetCookie?Account=fake_one&cookie=FAKE-COOKIE-3",
    ] {
        let answer = rig.call("POST", path, "").await;
        assert_eq!(answer.status, 400, "{path}: {}", answer.body);
        assert!(!answer.body.contains("FAKE"), "{}", answer.body);
    }
    let entries = rig.audit();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry["outcome"] == "refused"));
}

/// The original answered `SetRecommendedServer` failures the wrong way round
/// and never tried the first server.
#[tokio::test]
async fn a_recommended_server_is_reported_truthfully() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    let path = "/v2/SetRecommendedServer?Account=fake_one&PlaceId=1234";
    // The only server is the first one.
    let found = rig.call("POST", path, "").await;
    assert_eq!(found.status, 200, "{}", found.body);
    assert_eq!(found.json()["Success"], true);
    assert_eq!(found.json()["Message"], "Success");

    rig.api.servers.lock().unwrap()[0].playing = 10;
    let full = rig.call("POST", path, "").await;
    assert_eq!(full.status, 400, "{}", full.body);
    assert_eq!(full.json()["Success"], false);
    assert_eq!(full.json()["Message"], "Too many failed attempts");
}

#[tokio::test]
async fn launches_and_edits_reach_the_engine() {
    let rig = Rig::new().await;
    rig.settings(&ALL, true).await;
    let mut events = rig.events().await;
    let answer = rig
        .call(
            "POST",
            "/LaunchAccount?Account=fake_one&PlaceId=1234&JoinVIP=true",
            "https://www.roblox.com/games/1234/x?privateServerLinkCode=FAKE-CODE",
        )
        .await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    read_until(&mut events, r#""stage":"started""#).await;
    let launched = rig.launcher.launched.lock().unwrap().clone();
    assert!(matches!(
        &launched[0].1,
        JoinTarget::PrivateServer { link_code, .. } if link_code.0 == "FAKE-CODE"
    ));
    let in_address = "/LaunchAccount?Account=fake_one&PlaceId=1&JoinVIP=true&JobId=FAKE-CODE";
    assert_eq!(rig.call("POST", in_address, "").await.status, 400);

    let edit = r#"{"group":" ","fields":{"note":null,"new":"v"}}"#;
    let path = format!("/v1/accounts/{}", rig.first);
    assert_eq!(rig.call("PATCH", &path, edit).await.status, 200);
    let account = &rig.engine.accounts().unwrap()[0];
    assert_eq!(account.group, "Default");
    assert_eq!(account.fields.keys().collect::<Vec<_>>(), ["new"]);
    let long = format!(r#"{{"alias":"{}"}}"#, "a".repeat(51));
    assert_eq!(rig.call("PATCH", &path, &long).await.status, 400);
}

#[tokio::test]
async fn start_needs_the_switch_a_token_and_a_free_port() {
    let (engine, _, _, folder) = engine_with_accounts().await;
    let options = |port| Options::new(port, folder.path().join("audit.log"));
    let off = start(engine.clone(), options(0)).await.unwrap_err();
    assert!(matches!(off, StartError::Disabled));
    let mut settings = engine.settings().unwrap();
    settings.api.enabled = true;
    engine.set_settings(settings).await.unwrap();
    let none = start(engine.clone(), options(0)).await.unwrap_err();
    assert!(matches!(none, StartError::NoToken));
    engine.renew_api_token().await.unwrap();
    let running = start(engine.clone(), options(0)).await.unwrap();
    let address = running.address();
    assert!(address.ip().is_loopback());
    let taken = start(engine.clone(), options(address.port()))
        .await
        .unwrap_err();
    assert!(matches!(taken, StartError::PortInUse { .. }), "{taken:?}");
    assert!(taken.explain().next_step.contains("another port"));
    running.stop().await;
    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn stopping_ends_event_streams() {
    let mut rig = Rig::new().await;
    rig.settings(&ALL, false).await;
    let mut events = rig.events().await;
    rig.server.take().unwrap().stop().await;
    let mut rest = Vec::new();
    let _ = events.read_to_end(&mut rest).await;
}

#[tokio::test]
async fn connections_and_streams_are_limited() {
    let limits = Limits {
        max_event_streams: 1,
        ..Limits::default()
    };
    let rig = Rig::with_limits(limits).await;
    rig.settings(&ALL, false).await;
    let _open = rig.events().await;
    let second = rig.call("GET", "/v1/events", "").await;
    assert_eq!(second.status, 429, "{}", second.body);

    let limits = Limits {
        max_connections: 1,
        ..Limits::default()
    };
    let rig = Rig::with_limits(limits).await;
    let _idle = TcpStream::connect(("127.0.0.1", rig.port())).await.unwrap();
    assert_eq!(rig.call("GET", "/v1/accounts", "").await.status, 0);
}

/// The paused clock jumps over the time-outs, so nothing really waits.
#[tokio::test(start_paused = true)]
async fn stuck_clients_are_cut_off() {
    let rig = Rig::new().await;
    rig.settings(&ALL, false).await;
    let slow_head = rig.raw(b"GET /v1/accounts HTTP/1.1\r\nHost: ").await;
    assert_ne!(slow_head.status, 200);
    let slow_body = format!(
        "POST /v1/import HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{}Content-Length: 10\r\n\r\nabc",
        rig.port(),
        rig.bearer()
    );
    let answer = rig.raw(slow_body.as_bytes()).await;
    assert!(matches!(answer.status, 0 | 408), "{}", answer.status);
}
