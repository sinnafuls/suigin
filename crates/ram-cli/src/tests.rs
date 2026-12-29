use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ram_core::instance::ProcessKey;
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockLauncher, MockProcesses};
use ram_core::settings::ApiScope;
use ram_core::traits::{
    Backup, ImportPreview, LegacyImporter, ProcessSample, Vault, VaultData, VaultKey,
};
use ram_core::{AccountId, JoinTarget, PlaceId, PrivateCode, SecretString, VaultError};
use ram_engine::{ClientParts, Engine, Store};

use super::*;

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

/// The account file while the app has it open.
struct Held;

impl Vault for Held {
    fn exists(&self) -> bool {
        true
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        Err(VaultError::InUse)
    }
    fn open(&self, _: &VaultKey) -> Result<VaultData, VaultError> {
        Err(VaultError::InUse)
    }
    fn save(&self, _: &VaultData, _: &VaultKey) -> Result<(), VaultError> {
        Err(VaultError::InUse)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        Err(VaultError::InUse)
    }
    fn open_backup(&self, _: &str, _: &VaultKey) -> Result<VaultData, VaultError> {
        Err(VaultError::InUse)
    }
}

struct World {
    vault: Arc<MemoryVault>,
    api: Arc<MockApi>,
    launcher: Arc<MockLauncher>,
    processes: Arc<MockProcesses>,
    folder: tempfile::TempDir,
    first: AccountId,
    second: AccountId,
}

fn mock_api() -> MockApi {
    MockApi::default()
        .with_user("FAKE-COOKIE-1", 1, "fake_one")
        .with_user("FAKE-COOKIE-2", 2, "fake_two")
}

fn build(
    vault: Arc<dyn Vault>,
    api: Arc<MockApi>,
    launcher: Arc<MockLauncher>,
    processes: Arc<MockProcesses>,
    logs: &Path,
) -> Arc<Engine> {
    Engine::with_clients(
        Store::new(vault),
        api,
        Arc::new(NoImporter),
        ClientParts {
            launcher,
            guard: Arc::new(MockGuard::default()),
            processes,
            log_folder: logs.to_owned(),
        },
    )
}

struct Ran {
    code: u8,
    out: String,
    err: String,
}

impl Ran {
    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.out).unwrap()
    }
}

/// What a run is given besides its arguments.
#[derive(Default)]
struct With {
    held: bool,
    token: Option<String>,
    port: Option<u16>,
    password: Option<&'static str>,
    /// When Ctrl+C is pressed.
    interrupt: Option<Duration>,
}

impl World {
    /// Two accounts, a group with both, and `password` on the file.
    async fn new(password: Option<&str>) -> Self {
        let vault = Arc::new(MemoryVault::default());
        let api = Arc::new(mock_api());
        let launcher = Arc::new(MockLauncher::default());
        let processes = Arc::new(MockProcesses::default());
        let folder = tempfile::tempdir().unwrap();
        let engine = build(
            vault.clone(),
            api.clone(),
            launcher.clone(),
            processes.clone(),
            folder.path(),
        );
        let key = password.map_or(VaultKey::WindowsUser, |p| VaultKey::Password(p.into()));
        engine.unlock(key).await.unwrap();
        let first = engine.add_by_cookie("FAKE-COOKIE-1".into()).await.unwrap();
        let second = engine.add_by_cookie("FAKE-COOKIE-2".into()).await.unwrap();
        engine
            .edit_account(first, |a| a.alias = "Main".into())
            .await
            .unwrap();
        let private = JoinTarget::PrivateServer {
            place: PlaceId(5),
            link_code: PrivateCode("FAKE-LINK".into()),
            access_code: None,
        };
        engine.create_group("Farm").await.unwrap();
        engine
            .set_members("Farm", &[first, second], true)
            .await
            .unwrap();
        let mut config = engine.grouping().unwrap().config_or_default("Farm");
        config.places.insert(first, private);
        let place = JoinTarget::Place { place: PlaceId(5) };
        config.places.insert(second, place);
        engine.save_group_config(config).await.unwrap();
        let mut settings = engine.settings().unwrap();
        settings.launch.delay = Duration::ZERO;
        settings.launch.max_delay = Duration::ZERO;
        settings.launch.multi_instance = true;
        settings.launch.multi_instance_risk_accepted = true;
        settings.api.enabled = true;
        engine.set_settings(settings).await.unwrap();
        engine.renew_api_token().await.unwrap();
        Self {
            vault,
            api,
            launcher,
            processes,
            folder,
            first,
            second,
        }
    }

    async fn run(&self, line: &[&str], with: With) -> Ran {
        let vault: Arc<dyn Vault> = if with.held {
            Arc::new(Held)
        } else {
            self.vault.clone()
        };
        let (api, launcher) = (self.api.clone(), self.launcher.clone());
        let processes = self.processes.clone();
        let logs = self.folder.path().to_owned();
        let password = with.password;
        let host = Host {
            engine: Box::new(move |_| {
                let (api, launcher) = (api.clone(), launcher.clone());
                Ok(build(
                    vault.clone(),
                    api,
                    launcher,
                    processes.clone(),
                    &logs,
                ))
            }),
            token: with.token.map(SecretString::new),
            port: with.port.map(|p| p.to_string()),
            password: Box::new(move |_| Ok(password.unwrap_or("wrong").into())),
            interrupt: match with.interrupt {
                Some(Duration::ZERO) => Box::pin(std::future::ready(())),
                Some(after) => Box::pin(tokio::time::sleep(after)),
                None => Box::pin(std::future::pending()),
            },
        };
        let arguments = std::iter::once("suigin")
            .chain(line.iter().copied())
            .map(OsString::from)
            .collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = super::run(arguments, host, &mut out, &mut err).await;
        let ran = Ran {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        };
        let shown = format!("{}{}", ran.out, ran.err);
        assert!(!shown.contains("FAKE-"), "a secret was printed: {shown}");
        ran
    }

    fn launched(&self) -> Vec<(AccountId, JoinTarget)> {
        self.launcher.launched.lock().unwrap().clone()
    }

    /// The app: an engine with the file open, serving the API.
    async fn app(&self, scopes: &[ApiScope]) -> App {
        let engine = build(
            self.vault.clone(),
            self.api.clone(),
            self.launcher.clone(),
            self.processes.clone(),
            self.folder.path(),
        );
        engine.unlock(VaultKey::WindowsUser).await.unwrap();
        let mut settings = engine.settings().unwrap();
        settings.api.scopes = scopes.to_vec();
        engine.set_settings(settings).await.unwrap();
        let options = ram_server::Options::new(0, self.folder.path().join("audit.log"));
        let server = ram_server::start(engine.clone(), options).await.unwrap();
        App {
            token: engine.api_token().unwrap().unwrap().expose().clone(),
            port: server.address().port(),
            _server: server,
        }
    }
}

struct App {
    token: String,
    port: u16,
    _server: ram_server::Handle,
}

impl App {
    fn with(&self) -> With {
        With {
            held: true,
            token: Some(self.token.clone()),
            port: Some(self.port),
            ..With::default()
        }
    }
}

#[tokio::test(start_paused = true)]
async fn lists_accounts_and_groups_without_secrets() {
    let world = World::new(None).await;
    let text = world.run(&["list"], With::default()).await;
    assert_eq!(text.code, 0, "{}", text.err);
    assert!(
        text.out.contains("fake_one\tMain\t1\tDefault"),
        "{}",
        text.out
    );
    let json = world.run(&["list", "--json"], With::default()).await.json();
    assert_eq!(json["accounts"][1]["username"], "fake_two");
    assert_eq!(json["accounts"][0]["id"], world.first.to_string());
    let groups = world
        .run(&["--json", "group", "list"], With::default())
        .await
        .json();
    // Both accounts are in the default group and in the one made.
    let both = serde_json::json!([world.first, world.second]);
    assert_eq!(
        groups["groups"],
        serde_json::json!([
            { "name": "Default", "accounts": both },
            { "name": "Farm", "accounts": both },
        ])
    );
}

#[tokio::test(start_paused = true)]
async fn an_account_is_named_by_alias_username_or_user_id() {
    let world = World::new(None).await;
    for name in ["main", "FAKE_ONE", "1"] {
        let ran = world
            .run(&["launch", name, "--place", "9", "--json"], With::default())
            .await;
        assert_eq!(ran.code, 0, "{name}: {}", ran.err);
        assert_eq!(ran.json()["launches"][0]["status"], "started");
        assert_eq!(
            ran.json()["launches"][0]["account"],
            world.first.to_string()
        );
    }
    let unknown = world
        .run(&["launch", "nobody", "--place", "9"], With::default())
        .await;
    assert_eq!(unknown.code, 3, "{}", unknown.err);
    assert!(unknown.out.is_empty());
    assert_eq!(world.launched().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn an_ambiguous_name_lists_the_matches() {
    let world = World::new(None).await;
    let engine = build(
        world.vault.clone(),
        world.api.clone(),
        world.launcher.clone(),
        world.processes.clone(),
        world.folder.path(),
    );
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    engine
        .edit_account(world.second, |a| a.alias = "fake_one".into())
        .await
        .unwrap();
    let ran = world
        .run(&["launch", "fake_one", "--place", "9"], With::default())
        .await;
    assert_eq!(ran.code, 2);
    assert!(
        ran.err.contains("fake_one (alias \"Main\", user ID 1)"),
        "{}",
        ran.err
    );
    assert!(ran.err.contains("fake_two (alias \"fake_one\", user ID 2)"));
    assert!(world.launched().is_empty());
}

#[tokio::test(start_paused = true)]
async fn each_kind_of_target_reaches_the_launcher() {
    let world = World::new(None).await;
    let job = "11111111-2222-3333-4444-555555555555";
    let link = "https://www.roblox.com/games/9/x?privateServerLinkCode=abc";
    let lines: [&[&str]; 3] = [
        &["launch", "1", "--place", "9", "--job", job],
        &["launch", "1", "--place", "9", "--private-server", link],
        &["launch", "1", "--follow", "fake_two"],
    ];
    for line in lines {
        let ran = world.run(line, With::default()).await;
        assert_eq!(ran.code, 0, "{}", ran.err);
        assert_eq!(ran.out, "fake_one: started\n");
    }
    let launched = world.launched();
    assert!(matches!(launched[0].1, JoinTarget::Server { .. }));
    assert!(matches!(
        &launched[1].1,
        JoinTarget::PrivateServer { link_code, .. } if link_code.0 == "abc"
    ));
    assert!(matches!(launched[2].1, JoinTarget::FollowUser { .. }));
}

#[tokio::test(start_paused = true)]
async fn a_failed_launch_is_reported_with_exit_code_one() {
    let world = World::new(None).await;
    world
        .launcher
        .failures
        .lock()
        .unwrap()
        .push_back(ram_core::LaunchError::ClientNotFound);
    let ran = world
        .run(&["launch", "1", "--place", "9", "--json"], With::default())
        .await;
    assert_eq!(ran.code, 1);
    assert_eq!(ran.json()["launches"][0]["status"], "failed");
    let error: serde_json::Value = serde_json::from_str(ran.err.lines().last().unwrap()).unwrap();
    assert_eq!(error["error"]["code"], "launch_failed");
}

#[tokio::test(start_paused = true)]
async fn a_group_stays_open_until_its_clients_close_or_ctrl_c() {
    let world = World::new(None).await;
    // The mock processes are never listed, so the first scan finds them gone.
    let closed = world
        .run(&["group", "launch", "farm"], With::default())
        .await;
    assert_eq!(closed.code, 0, "{}", closed.err);
    assert!(closed.err.contains("Staying open"), "{}", closed.err);
    assert_eq!(closed.out, "fake_one: started\nfake_two: started\n");

    let with = With {
        interrupt: Some(Duration::ZERO),
        ..With::default()
    };
    let interrupted = world.run(&["group", "launch", "Farm"], with).await;
    assert_eq!(interrupted.code, 1, "{}", interrupted.err);

    // Clients that stay open hold the command until Ctrl+C.
    let running = |pid| ProcessSample {
        key: ProcessKey { pid, started: 1 },
        memory_bytes: 0,
        cpu_percent: 0.0,
        window_title: None,
        is_tray: false,
        responding: Some(true),
    };
    let next = u32::try_from(world.launched().len()).unwrap() + 1;
    let both = [running(next), running(next + 1)];
    world.processes.running.lock().unwrap().extend(both);
    let with = With {
        interrupt: Some(Duration::from_secs(600)),
        ..With::default()
    };
    let started = tokio::time::Instant::now();
    let held = world.run(&["group", "launch", "Farm"], with).await;
    assert_eq!(held.code, 0, "{}", held.err);
    assert!(started.elapsed() >= Duration::from_secs(600));
    assert!(world.processes.closed.lock().unwrap().is_empty());

    let missing = world
        .run(&["group", "launch", "none"], With::default())
        .await;
    assert_eq!(missing.code, 3);
    assert!(missing.err.contains("no group called"), "{}", missing.err);
}

#[tokio::test(start_paused = true)]
async fn a_password_protected_vault_asks_for_it() {
    let world = World::new(Some("FAKE-PASSWORD")).await;
    let with = |password| With {
        password: Some(password),
        ..With::default()
    };
    let right = world.run(&["list"], with("FAKE-PASSWORD")).await;
    assert_eq!(right.code, 0, "{}", right.err);
    let wrong = world.run(&["list"], with("FAKE-OTHER")).await;
    assert_eq!(wrong.code, 4, "{}", wrong.err);
}

#[tokio::test]
async fn usage_errors_exit_two_and_never_repeat_a_secret() {
    let world = World::new(None).await;
    for line in [
        &["list", "--password", "FAKE-PASSWORD"][..],
        &["list", "--token=FAKE-TOKEN"],
    ] {
        let ran = world.run(line, With::default()).await;
        assert_eq!(ran.code, 2);
        assert!(ran.err.contains("never taken on the command line"));
    }
    for line in [
        &["launch", "1"][..],
        &["launch", "1", "--job", "x"],
        &["launch", "1", "--place", "1", "--follow", "a"],
        &["nothing"],
    ] {
        assert_eq!(world.run(line, With::default()).await.code, 2, "{line:?}");
    }
    let help = world.run(&["--help"], With::default()).await;
    assert_eq!(help.code, 0);
    assert!(help.out.contains("group"));
}

#[tokio::test]
async fn no_vault_is_not_found() {
    let mut world = World::new(None).await;
    world.vault = Arc::new(MemoryVault::default());
    assert_eq!(world.run(&["list"], With::default()).await.code, 3);
}

#[tokio::test]
async fn goes_through_the_app_while_it_holds_the_vault() {
    let world = World::new(None).await;
    let app = world.app(&[ApiScope::ReadAccounts, ApiScope::Launch]).await;
    let list = world.run(&["list", "--json"], app.with()).await;
    assert_eq!(list.code, 0, "{}", list.err);
    assert_eq!(list.json()["accounts"][0]["alias"], "Main");
    let groups = world.run(&["group", "list"], app.with()).await;
    assert_eq!(groups.out, "Default\t2 account(s)\nFarm\t2 account(s)\n");

    let group = world
        .run(&["group", "launch", "farm", "--json"], app.with())
        .await;
    assert_eq!(group.code, 0, "{}", group.err);
    assert!(group.err.is_empty(), "the app holds the lock, not us");
    assert_eq!(group.json()["group"], "Farm");
    assert_eq!(group.json()["queued"], 2);
    assert_eq!(group.json()["launches"][1]["status"], "queued");
    // Asked again, with the accounts on their way or running.
    let again = world.run(&["group", "launch", "Farm"], app.with()).await;
    assert_eq!(again.code, 0, "{}", again.err);
    let launch = world
        .run(&["launch", "Main", "--place", "9", "--json"], app.with())
        .await;
    assert_eq!(launch.code, 0, "{}", launch.err);
    assert_eq!(launch.json()["launches"][0]["status"], "queued");
    let follow = world
        .run(&["launch", "2", "--follow", "fake_one"], app.with())
        .await;
    assert_eq!(follow.code, 0, "{}", follow.err);
    let unknown = world.run(&["group", "launch", "none"], app.with()).await;
    assert_eq!(unknown.code, 3, "{}", unknown.err);
}

#[tokio::test]
async fn says_how_to_turn_the_api_on() {
    let world = World::new(None).await;
    let held = || With {
        held: true,
        ..With::default()
    };
    let no_token = world.run(&["list"], held()).await;
    assert_eq!(no_token.code, 4);
    for part in ["SUIGIN_API_TOKEN", "Local API", "List accounts", "7963"] {
        assert!(no_token.err.contains(part), "{part}: {}", no_token.err);
    }
    // Nothing listens on port 1.
    let off = With {
        token: Some("FAKE-TOKEN".into()),
        port: Some(1),
        ..held()
    };
    let off = world.run(&["list"], off).await;
    assert_eq!(off.code, 4, "{}", off.err);
    assert!(off.err.contains("does not answer"));

    let app = world.app(&[]).await;
    let mut wrong = app.with();
    wrong.token = Some("FAKE-TOKEN".into());
    let wrong = world.run(&["list"], wrong).await;
    assert_eq!(wrong.code, 4, "{}", wrong.err);
    let no_scope = world.run(&["list"], app.with()).await;
    assert_eq!(no_scope.code, 4);
    assert!(no_scope.err.contains("read_accounts"), "{}", no_scope.err);
}

#[test]
fn a_group_name_that_fits_two_is_ambiguous() {
    let group = |name: &str| GroupView {
        name: name.into(),
        accounts: Vec::new(),
    };
    let groups = [group("a"), group("A")];
    let failure = names::group(&groups, "a").unwrap_err();
    assert_eq!(failure.exit, Exit::Usage);
    assert!(failure.message.contains("a (0 accounts); A (0 accounts)"));
}

/// Changes the file between two runs, as the app would have.
async fn change(world: &World, what: impl AsyncFnOnce(&Arc<Engine>)) {
    let engine = build(
        world.vault.clone(),
        world.api.clone(),
        world.launcher.clone(),
        world.processes.clone(),
        world.folder.path(),
    );
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    what(&engine).await;
    engine.flush().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_group_with_nothing_to_start_says_why() {
    let world = World::new(None).await;
    change(&world, async |engine| {
        engine.create_group("Empty").await.unwrap();
    })
    .await;
    let empty = world
        .run(&["group", "launch", "empty", "--json"], With::default())
        .await;
    assert_eq!(empty.code, 3, "{}", empty.err);
    assert!(empty.err.contains("empty_group"), "{}", empty.err);

    change(&world, async |engine| {
        let both = [world.first, world.second];
        engine.set_done(&both, true).await.unwrap();
    })
    .await;
    let finished = world
        .run(&["group", "launch", "Farm", "--json"], With::default())
        .await;
    assert_eq!(finished.code, 1, "{}", finished.err);
    assert!(
        finished.err.contains("nothing_to_start"),
        "{}",
        finished.err
    );
    assert!(world.launched().is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_account_in_two_groups_is_launched_from_either() {
    let world = World::new(None).await;
    change(&world, async |engine| {
        engine.create_group("Solo").await.unwrap();
        engine
            .set_members("Solo", &[world.second], true)
            .await
            .unwrap();
        let mut config = engine.grouping().unwrap().config_or_default("Solo");
        let target = JoinTarget::Place { place: PlaceId(77) };
        config.places.insert(world.second, target);
        engine.save_group_config(config).await.unwrap();
    })
    .await;
    let ran = world
        .run(&["group", "launch", "solo"], With::default())
        .await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(ran.out, "fake_two: started\n");
    // Its game in the other group is not the one used.
    let target = JoinTarget::Place { place: PlaceId(77) };
    assert_eq!(world.launched(), [(world.second, target)]);
}

mod done;
mod lag;
mod mcp;

#[tokio::test(start_paused = true)]
async fn the_status_counts_and_names_nobody() {
    let world = World::new(None).await;
    let text = world.run(&["status"], With::default()).await;
    assert_eq!(text.code, 0, "{}", text.err);
    assert!(text.out.contains("2 accounts, 2 ok"), "{}", text.out);
    assert!(text.out.contains("app not running"), "{}", text.out);
    assert!(!text.out.contains("fake_"), "{}", text.out);
    let json = world.run(&["status", "--json"], With::default()).await;
    let value: serde_json::Value = serde_json::from_str(&json.out).unwrap();
    assert_eq!(value["accounts"], 2);
    assert!(value["clients"].is_null());
}
