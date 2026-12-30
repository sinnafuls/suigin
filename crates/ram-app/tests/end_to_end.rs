//! The real parts joined as in `main.rs`, against a mock server and a stub
//! client: import, health check, Quick Log In, launch, watch, close, reopen.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ram_api::{Endpoints, RobloxClient};
use ram_core::instance::{ConnectionState, ProcessKey, ProcessPriority, WindowRect};
use ram_core::mock::MockGuard;
use ram_core::privacy::RobloxOpen;
use ram_core::quick_login::QuickLoginCode;
use ram_core::settings::LaunchSettings;
use ram_core::traits::{ClientLauncher, LaunchRequest, ProcessControl, ProcessSample, VaultKey};
use ram_core::{
    ApiError, Event, JoinTarget, LaunchError, LaunchStage, PlaceId, SessionHealth, VaultError,
    WatchError,
};
use ram_engine::{ClientParts, Engine, EngineError, Store};
use ram_launch::WindowsLauncher;
use ram_vault::{FileVault, LegacyFiles};
use ram_watch::WindowsProcesses;
use serde_json::json;
use tokio::sync::broadcast::Receiver;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const LEGACY: &[u8] = include_bytes!("../../../docs/legacy-vectors/password1.AccountData.json");
const ENTER: &str = "/auth-token-service/v1/login/enterCode";
const VALIDATE: &str = "/auth-token-service/v1/login/validateCode";

type Started = Arc<Mutex<HashSet<ProcessKey>>>;

struct Launcher(WindowsLauncher, Started);

#[async_trait]
impl ClientLauncher for Launcher {
    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        let process = self.0.launch(request).await?;
        self.1.lock().unwrap().extend(process);
        Ok(process)
    }
    fn configure(&self, settings: &LaunchSettings) {
        self.0.configure(settings);
    }
}

/// The real process access, blind to every client this test did not start, so
/// that a Roblox running on this PC is never touched.
struct OwnOnly(WindowsProcesses, Started);

impl OwnOnly {
    fn own(&self, process: ProcessKey) -> Result<&WindowsProcesses, WatchError> {
        if self.1.lock().unwrap().contains(&process) {
            Ok(&self.0)
        } else {
            Err(WatchError::Gone)
        }
    }
}

impl ProcessControl for OwnOnly {
    fn list(&self) -> Result<Vec<ProcessSample>, WatchError> {
        let mut all = self.0.list()?;
        all.retain(|sample| self.own(sample.key).is_ok());
        Ok(all)
    }
    fn roblox_open(&self) -> Result<RobloxOpen, WatchError> {
        // Whatever runs on this PC is not the test's to judge or close.
        Ok(RobloxOpen::Client)
    }
    fn close_tray(&self) -> Result<(), WatchError> {
        Err(WatchError::Gone)
    }
    fn close(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.own(process)?.close(process)
    }
    fn kill(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.own(process)?.kill(process)
    }
    fn suspend(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.own(process)?.suspend(process)
    }
    fn resume(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.own(process)?.resume(process)
    }
    fn runs(&self, program: &std::path::Path) -> Result<bool, WatchError> {
        self.0.runs(program)
    }
    fn start(&self, _: &std::path::Path) -> Result<(), WatchError> {
        Err(WatchError::Gone)
    }
    fn set_priority(&self, process: ProcessKey, to: ProcessPriority) -> Result<(), WatchError> {
        self.own(process)?.set_priority(process, to)
    }
    fn window_rect(&self, process: ProcessKey) -> Result<WindowRect, WatchError> {
        self.own(process)?.window_rect(process)
    }
    fn move_window(&self, process: ProcessKey, rect: WindowRect) -> Result<(), WatchError> {
        self.own(process)?.move_window(process, rect)
    }
    fn focus(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.own(process)?.focus(process)
    }
    fn minimise(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.own(process)?.minimise(process)
    }
    fn monitors(&self) -> Result<Vec<WindowRect>, WatchError> {
        self.0.monitors()
    }
    fn memory_load(&self) -> Result<u8, WatchError> {
        self.0.memory_load()
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn build(server: &MockServer, pc: &Path, vault: &Path) -> Arc<Engine> {
    let store = Store::new(Arc::new(FileVault::new(vault.to_owned())));
    let api = RobloxClient::new(Endpoints::all_at(server.uri()), store.clone()).unwrap();
    let started = Started::default();
    let launcher = WindowsLauncher::confined_to(pc.to_owned(), LaunchSettings::default());
    let parts = ClientParts {
        launcher: Arc::new(Launcher(launcher, started.clone())),
        guard: Arc::new(MockGuard::default()),
        processes: Arc::new(OwnOnly(WindowsProcesses::new(), started)),
        log_folder: pc.join("Roblox").join("logs"),
    };
    Engine::with_clients(store, Arc::new(api), Arc::new(LegacyFiles::new()), parts)
}

async fn on(server: &MockServer, verb: &str, at: &str, times: u64, reply: ResponseTemplate) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(reply)
        .up_to_n_times(times)
        .mount(server)
        .await;
}

async fn serve() -> MockServer {
    const ALWAYS: u64 = u64::MAX;
    let server = MockServer::start().await;
    // Any other cookie falls through to the 401 below.
    Mock::given(path("/v1/users/authenticated"))
        .and(header("cookie", ".ROBLOSECURITY=FAKE-COOKIE-1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": 1, "name": "FakeUserOne", "displayName": "One" })),
        )
        .mount(&server)
        .await;
    let expired = ResponseTemplate::new(401);
    on(&server, "GET", "/v1/users/authenticated", ALWAYS, expired).await;

    // A dead code first, then a CSRF refusal, then success.
    let dead = ResponseTemplate::new(400).set_body_string("\"CodeInvalid\"");
    on(&server, "POST", ENTER, 1, dead).await;
    let refused = ResponseTemplate::new(403).append_header("x-csrf-token", "FAKE-CSRF");
    on(&server, "POST", ENTER, 1, refused).await;
    let device = json!({ "deviceInfo": "Test phone", "location": "Nowhere" });
    let device = ResponseTemplate::new(200).set_body_json(device);
    on(&server, "POST", ENTER, ALWAYS, device).await;
    let empty = || ResponseTemplate::new(200).set_body_json(json!({}));
    on(&server, "POST", VALIDATE, ALWAYS, empty()).await;

    on(&server, "GET", "/v1/client-assertion/", ALWAYS, empty()).await;
    let ticket = empty().append_header("rbx-authentication-ticket", "FAKE-TICKET");
    let at = "/v1/authentication-ticket/";
    on(&server, "POST", at, ALWAYS, ticket).await;
    server
}

async fn wait_for<T>(events: &mut Receiver<Event>, mut pick: impl FnMut(Event) -> Option<T>) -> T {
    let wait = async {
        loop {
            if let Some(found) = pick(events.recv().await.unwrap()) {
                return found;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .unwrap()
}

/// What the client would log once it is in the game.
fn write_client_log(pc: &Path, uri: &str) {
    let tracker: String = uri
        .split_once("browsertrackerid:")
        .unwrap()
        .1
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let now = time::OffsetDateTime::now_utc();
    let (date, clock) = (now.date(), now.time());
    let (hour, minute, second) = clock.as_hms();
    let stamp = format!("{date}T{hour:02}:{minute:02}:{second:02}.000Z,1.000000,1a2b,6");
    let lines = [
        format!("[FLog::LogWin32BTId] placeholder websiteBTId is {tracker}"),
        "[FLog::Output] ! Joining game '00000000-0000-4000-8000-000000000001' \
         place 1818 at 192.0.2.1"
            .to_owned(),
        "[FLog::Network] Replicator created: 0000".to_owned(),
    ];
    let text: String = lines.map(|line| format!("{stamp} {line}\n")).concat();
    let day = date.to_string().replace('-', "");
    let name = format!("0.700.0.1_{day}T{hour:02}{minute:02}{second:02}Z_Player_AB12C_last.log");
    let folder = pc.join("Roblox").join("logs");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(name), text).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn import_quick_login_launch_and_reopen() {
    let log = Log::default();
    let writer = log.clone();
    let lines = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(lines).unwrap();

    let server = serve().await;
    let (pc, old, new) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let engine = build(&server, pc.path(), new.path());
    assert_eq!(engine.vault_needs_password().await.unwrap(), None);
    engine.unlock(VaultKey::WindowsUser).await.unwrap();

    // Import: asks for the password, shows a preview, leaves the file alone.
    let file = old.path().join("AccountData.json");
    std::fs::write(&file, LEGACY).unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    assert!(matches!(
        engine.preview_import(file.clone(), None).await,
        Err(EngineError::Vault(VaultError::PasswordRequired))
    ));
    let password = Some("test1234".into());
    let preview = engine.preview_import(file.clone(), password).await.unwrap();
    assert_eq!(preview.problems, []);
    assert!(engine.accounts().unwrap().is_empty(), "saved too early");
    assert_eq!(engine.commit_import(preview, false).await.unwrap().added, 2);
    assert_eq!(std::fs::read(&file).unwrap(), LEGACY);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), modified);
    let accounts = engine.accounts().unwrap();
    let names: Vec<_> = accounts.iter().map(|a| a.username.as_str()).collect();
    assert_eq!(names, ["FakeUserOne", "FakeUserTwo"]);
    let (one, two) = (accounts[0].id, accounts[1].id);

    // Health: the expired account does not hide the working one.
    let mut events = engine.events();
    engine.check_health(&[two, one]).await.unwrap();
    for expected in [(two, SessionHealth::Expired), (one, SessionHealth::Healthy)] {
        let seen = wait_for(&mut events, |event| match event {
            Event::Health { account, health } => Some((account, health)),
            _ => None,
        });
        assert_eq!(seen.await, expected);
    }

    // Quick Log In: a dead code is an ordinary error and the next one works.
    let code = || QuickLoginCode::parse("FAKE12").unwrap();
    assert!(matches!(
        engine.look_up_code(one, code()).await,
        Err(EngineError::Api(ApiError::CodeInvalidOrExpired))
    ));
    let approval = engine.look_up_code(one, code()).await.unwrap();
    assert_eq!(approval.device().device.as_deref(), Some("Test phone"));
    let sent = |to: &'static str| {
        let server = &server;
        async move {
            let all = server.received_requests().await.unwrap();
            all.iter().filter(|r| r.url.path() == to).count()
        }
    };
    assert_eq!(sent(VALIDATE).await, 0, "approved without being told");
    engine.approve_code(approval).await.unwrap();
    assert_eq!((sent(ENTER).await, sent(VALIDATE).await), (3, 1));

    // Launch the stub, which `cargo test` builds into the `examples` folder of
    // the profile. How deep below that this test lies depends on Cargo's version.
    let test = std::env::current_exe().unwrap();
    let stub = test
        .ancestors()
        .map(|folder| folder.join("examples").join("client_stub.exe"))
        .find(|stub| stub.is_file())
        .expect("`--test end_to_end` alone does not build the stub, add `--examples`");
    let client = pc.path().join(r"Roblox\Versions\version-fake");
    std::fs::create_dir_all(&client).unwrap();
    let client = client.join("RobloxPlayerBeta.exe");
    std::fs::copy(stub, &client).unwrap();
    let place = PlaceId(1818);
    engine
        .launch(vec![(one, JoinTarget::Place { place })])
        .unwrap();
    let stage = wait_for(&mut events, |event| match event {
        Event::Launch { stage, .. } if stage.is_final() => Some(stage),
        _ => None,
    });
    let LaunchStage::Started {
        process: Some(process),
    } = stage.await
    else {
        panic!("not started");
    };
    let arguments = client.with_extension("args");
    let started = async {
        while !arguments.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), started)
        .await
        .unwrap();
    let uri = std::fs::read_to_string(&arguments).unwrap();
    assert!(uri.starts_with("roblox-player:1+") && uri.contains("FAKE-TICKET"));

    // Watch it join, then close it.
    write_client_log(pc.path(), &uri);
    let seen = wait_for(&mut events, |event| match event {
        Event::Instance { instance } if instance.connection == ConnectionState::InGame => {
            Some(instance)
        }
        _ => None,
    });
    let seen = seen.await;
    assert_eq!((seen.process, seen.account), (process, Some(one)));
    assert_eq!(seen.place, Some(place));
    engine.close_client(process).await.unwrap();
    wait_for(&mut events, |event| match event {
        Event::InstanceGone { process: gone, .. } => (gone == process).then_some(()),
        _ => None,
    })
    .await;

    // Everything is still there after a restart.
    engine.flush().await.unwrap();
    drop(engine);
    let engine = build(&server, pc.path(), new.path());
    let reopened = async {
        // The first engine lets go of its file once its tasks have ended.
        while let Err(error) = engine.unlock(VaultKey::WindowsUser).await {
            assert!(matches!(error, EngineError::Vault(VaultError::InUse)));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), reopened)
        .await
        .unwrap();
    let accounts = engine.accounts().unwrap();
    assert_eq!(accounts.len(), 2);
    let today = time::OffsetDateTime::now_utc() - time::Duration::hours(1);
    assert!(accounts[0].last_used.unwrap() > today);

    let vault = std::fs::read(new.path().join("vault.ram")).unwrap();
    let log = log.0.lock().unwrap().clone();
    assert!(String::from_utf8_lossy(&log).contains("authentication-ticket"));
    for (name, bytes) in [("vault", vault), ("log", log)] {
        assert!(!bytes.windows(5).any(|w| w == b"FAKE-"), "secret in {name}");
        assert!(!bytes.windows(6).any(|w| w == b"FAKE12"), "code in {name}");
    }
}
