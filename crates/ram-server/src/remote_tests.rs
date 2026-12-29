use ram_core::VaultError;
use ram_core::mock::{MemoryVault, MockApi};
use ram_core::scripts::{HostKind, ScriptHost};
use ram_core::settings::RemoteSettings;
use ram_core::traits::{ImportPreview, LegacyImporter, VaultKey};
use ram_core::{JoinTarget, PlaceId};
use ram_engine::Store;

use super::*;

#[path = "remote_protected_tests.rs"]
mod protected;

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

#[derive(Default)]
struct FakePower(Mutex<Vec<PowerAction>>);

impl Power for FakePower {
    fn run(&self, action: PowerAction) -> io::Result<()> {
        self.0.lock().unwrap().push(action);
        Ok(())
    }
}

struct Rig {
    engine: Arc<Engine>,
    handler: RemoteHandler,
    power: Arc<FakePower>,
    pending: PendingPower,
    heard: Arc<Mutex<Vec<Heard>>>,
    folder: tempfile::TempDir,
    next: Mutex<u32>,
}

impl Rig {
    async fn new(scopes: &[RemoteScope], allow_power: bool) -> Self {
        Self::build(scopes, allow_power, None).await
    }

    /// One that can start clients.
    async fn with_clients(scopes: &[RemoteScope]) -> Self {
        let parts = ram_engine::ClientParts {
            launcher: Arc::new(ram_core::mock::MockLauncher::default()),
            guard: Arc::new(ram_core::mock::MockGuard::default()),
            processes: Arc::new(ram_core::mock::MockProcesses::default()),
            log_folder: std::env::temp_dir().join("suigin-no-such-logs"),
        };
        Self::build(scopes, false, Some(parts)).await
    }

    async fn build(
        scopes: &[RemoteScope],
        allow_power: bool,
        parts: Option<ram_engine::ClientParts>,
    ) -> Self {
        let api = MockApi::default().with_user("FAKE-COOKIE-1", 1, "one");
        let api = Arc::new(api.with_user("FAKE-COOKIE-2", 2, "two"));
        let store = Store::new(Arc::new(MemoryVault::default()));
        let importer = Arc::new(NoImporter);
        let engine = match parts {
            Some(parts) => Engine::with_clients(store, api, importer, parts),
            None => Engine::new(store, api, importer),
        };
        engine.unlock(VaultKey::WindowsUser).await.unwrap();
        engine
            .add_by_cookie(SecretString::new("FAKE-COOKIE-1".into()))
            .await
            .unwrap();
        let mut settings = engine.settings().unwrap();
        let endpoint = "https://remote.example".to_owned();
        settings.remote = RemoteSettings {
            enabled: true,
            accepted_endpoint: Some(endpoint.clone()),
            endpoint,
            scopes: scopes.to_vec(),
            allow_power,
            ..RemoteSettings::default()
        };
        engine.set_settings(settings).await.unwrap();
        let folder = tempfile::tempdir().unwrap();
        let power = Arc::new(FakePower::default());
        let pending = PendingPower::default();
        let heard = Arc::default();
        let handler = Self::handler(&engine, &power, &pending, &heard, folder.path());
        Self {
            engine,
            handler,
            power,
            pending,
            heard,
            folder,
            next: Mutex::new(0),
        }
    }

    fn handler(
        engine: &Arc<Engine>,
        power: &Arc<FakePower>,
        pending: &PendingPower,
        heard: &Arc<Mutex<Vec<Heard>>>,
        folder: &Path,
    ) -> RemoteHandler {
        let heard = Arc::clone(heard);
        RemoteHandler::new(
            engine.clone(),
            power.clone(),
            pending.clone(),
            folder.to_owned(),
            Box::new(move |what| heard.lock().unwrap().push(what)),
        )
    }

    fn restart(&mut self) {
        self.handler = Self::handler(
            &self.engine,
            &self.power,
            &self.pending,
            &self.heard,
            self.folder.path(),
        );
    }

    async fn send(&self, id: &str, action: &str, payload: Value, users: &[u64]) -> Reply {
        self.handler
            .handle(Command {
                command_id: id.to_owned(),
                action: action.to_owned(),
                payload,
                user_ids: users.to_vec(),
            })
            .await
    }

    async fn ask(&self, action: &str, payload: Value, users: &[u64]) -> Reply {
        let id = {
            let mut next = self.next.lock().unwrap();
            *next += 1;
            format!("id-{next}")
        };
        self.send(&id, action, payload, users).await
    }

    fn log(&self, name: &str) -> String {
        fs::read_to_string(self.folder.path().join(name)).unwrap_or_default()
    }
}

const EVERY_SCOPE: [RemoteScope; 4] = [
    RemoteScope::Manage,
    RemoteScope::Settings,
    RemoteScope::Scripts,
    RemoteScope::ReadCookies,
];

#[tokio::test]
async fn cookies_are_given_only_with_their_own_scope_and_named_accounts() {
    let others = [
        RemoteScope::Manage,
        RemoteScope::Settings,
        RemoteScope::Scripts,
    ];
    let rig = Rig::new(&others, true).await;
    let refused = rig.ask("get_cookies", Value::Null, &[1]).await;
    assert_eq!(refused.status, Status::Failed);
    assert!(!refused.detail.to_string().contains("FAKE-COOKIE"));

    let rig = Rig::new(&[RemoteScope::ReadCookies], false).await;
    let all = rig.ask("get_cookies", Value::Null, &[]).await;
    assert_eq!(all.status, Status::Failed, "never all of them by default");
    let given = rig.ask("get_cookies", Value::Null, &[1]).await;
    assert_eq!(given.status, Status::Ok);
    assert_eq!(given.detail[0]["cookie"], "FAKE-COOKIE-1");
    let log = rig.log("remote-cookie-audit.log");
    assert_eq!(log.lines().count(), 1);
    assert!(!log.contains("FAKE-COOKIE"));
    assert!(!rig.log("remote-audit.log").contains("FAKE-COOKIE"));
    // Said once, for the one command that was answered.
    assert_eq!(*rig.heard.lock().unwrap(), [Heard::Cookies(1)]);
}

#[tokio::test]
async fn no_cookie_is_given_when_it_cannot_be_recorded() {
    let rig = Rig::new(&[RemoteScope::ReadCookies], false).await;
    fs::create_dir(rig.folder.path().join("remote-cookie-audit.log")).unwrap();
    let reply = rig.ask("get_cookies", Value::Null, &[1]).await;
    assert_eq!(reply.status, Status::Failed);
    assert!(!reply.detail.to_string().contains("FAKE-COOKIE"));
}

#[tokio::test]
async fn a_command_id_runs_once_even_after_a_restart() {
    let mut rig = Rig::new(&[], true).await;
    let first = rig.send("x", "restart_pc", Value::Null, &[]).await;
    assert_eq!(first.status, Status::Ok);
    let again = rig.send("x", "restart_pc", Value::Null, &[]).await;
    assert_eq!(again.status, Status::Ignored);
    rig.restart();
    let after = rig.send("x", "shutdown_pc", Value::Null, &[]).await;
    assert_eq!(after.status, Status::Ignored);
    assert_eq!(*rig.power.0.lock().unwrap(), [PowerAction::Restart]);

    fs::write(rig.folder.path().join("remote-seen.json"), "broken").unwrap();
    rig.restart();
    let unsure = rig.send("y", "restart_pc", Value::Null, &[]).await;
    assert_eq!(unsure.status, Status::Failed);
}

#[tokio::test]
async fn power_commands_need_their_setting() {
    let rig = Rig::new(&EVERY_SCOPE, false).await;
    for action in ["restart_pc", "shutdown_pc"] {
        assert_eq!(
            rig.ask(action, Value::Null, &[]).await.status,
            Status::Failed
        );
    }
    assert!(rig.power.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_a_shutdown_asked_from_here_is_cancelled() {
    let rig = Rig::new(&[], true).await;
    let cancel = || rig.ask("cancel_power", Value::Null, &[]);
    assert_eq!(cancel().await.status, Status::Ignored);
    assert!(rig.power.0.lock().unwrap().is_empty());

    rig.ask("restart_pc", Value::Null, &[]).await;
    assert_eq!(cancel().await.status, Status::Ok);
    assert_eq!(cancel().await.status, Status::Ignored);
    let ran = [PowerAction::Restart, PowerAction::Cancel];
    assert_eq!(*rig.power.0.lock().unwrap(), ran);

    // Its delay is over.
    rig.ask("shutdown_pc", Value::Null, &[]).await;
    *rig.pending.lock().unwrap() = Some(Instant::now());
    assert_eq!(cancel().await.status, Status::Ignored);
    assert_eq!(rig.power.0.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn told_settings_hold_no_path_or_user_name() {
    let rig = Rig::new(&[], false).await;
    let home = std::path::PathBuf::from(r"C:\Users\FAKE-USER");
    let host = ScriptHost {
        kind: HostKind::Custom,
        root: home.join("host"),
        autoexec: vec![home.join("host").join("autoexec")],
        workspace: Some(home.join("host").join("workspace")),
        exe: Some(home.join("host.exe")),
    };
    rig.engine
        .change_settings(|s| {
            s.scripts.hosts.push(host.clone());
            s.scripts.retired.push(host.clone());
            s.launch.custom_client_settings = Some(home.join("client.json"));
            s.launch.multi_instance_helper = Some(home.join("helper.exe"));
            s.api.port = 4321;
        })
        .await
        .unwrap();
    let told = rig.ask("get_settings", Value::Null, &[]).await;
    let text = told.detail.to_string();
    for private in ["FAKE-USER", "Users", "4321", "remote.example", "api"] {
        assert!(!text.contains(private), "{private}: {text}");
    }
    assert_eq!(told.detail["script_hosts"], 1);
}

#[tokio::test]
async fn a_folder_that_fails_does_not_keep_a_script_in_the_others() {
    let rig = Rig::new(&[RemoteScope::Scripts], false).await;
    let root = tempfile::tempdir().unwrap();
    let gone = root.path().join("gone");
    let there = root.path().join("autoexec");
    fs::create_dir(&there).unwrap();
    let host = ScriptHost {
        kind: HostKind::Custom,
        root: root.path().to_owned(),
        autoexec: vec![gone, there.clone()],
        workspace: None,
        exe: None,
    };
    rig.engine
        .change_settings(|s| s.scripts.hosts.push(host))
        .await
        .unwrap();
    let written = there.join("suigin-remote-a.lua");
    for (action, payload, is_there) in [
        ("post_scripts", json!({ "name": "a", "content": "x" }), true),
        ("delete_script", json!({ "name": "a" }), false),
    ] {
        let reply = rig.ask(action, payload, &[]).await;
        assert_eq!(reply.status, Status::Failed, "{action}");
        assert!(
            reply.detail.to_string().contains("1 of 2"),
            "{}",
            reply.detail
        );
        assert_eq!(written.exists(), is_there, "{action}");
    }
}

#[tokio::test]
async fn remote_scripts_go_with_their_permission() {
    for change in [
        |s: &mut Settings| s.remote.scopes.clear(),
        |s: &mut Settings| s.remote.enabled = false,
        |s: &mut Settings| s.remote.endpoint = "https://elsewhere.example".to_owned(),
    ] {
        let rig = Rig::new(&[RemoteScope::Scripts], false).await;
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("autoexec");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("mine.lua"), "kept").unwrap();
        fs::write(folder.join("suigin-heartbeat.lua"), "kept").unwrap();
        let host = ScriptHost {
            kind: HostKind::Custom,
            root: root.path().to_owned(),
            autoexec: vec![folder.clone(), root.path().join("gone")],
            workspace: None,
            exe: None,
        };
        rig.engine
            .change_settings(|s| s.scripts.hosts.push(host))
            .await
            .unwrap();
        let script = json!({ "name": "a", "content": "x" });
        rig.ask("post_scripts", script, &[]).await;
        let written = folder.join("suigin-remote-a.lua");
        assert!(written.exists());
        let mut settings = rig.engine.settings().unwrap();
        change(&mut settings);
        rig.engine.set_settings(settings).await.unwrap();
        assert!(!written.exists());
        assert!(folder.join("mine.lua").exists());
        assert!(folder.join("suigin-heartbeat.lua").exists());
    }
}

#[test]
fn the_power_commands_give_a_minute_and_can_be_cancelled() {
    for (action, switch) in [(PowerAction::Restart, "/r"), (PowerAction::ShutDown, "/s")] {
        assert_eq!(arguments(action)[..4], [switch, "/t", "60", "/f"]);
    }
    assert_eq!(arguments(PowerAction::Cancel), ["/a"]);
}

#[tokio::test]
async fn a_remote_change_of_settings_cannot_turn_anything_risky_on() {
    let rig = Rig::new(&[RemoteScope::Settings], false).await;
    let before = rig.engine.settings().unwrap();
    for risky in [
        json!({ "api": { "enabled": true } }),
        json!({ "remote": { "allow_power": true, "scopes": ["read_cookies"] } }),
        json!({ "multi_instance": true }),
        json!({ "launch": { "multi_instance": true, "multi_instance_risk_accepted": true } }),
        json!({ "hide_usernames": true, "allow_power": true }),
    ] {
        let reply = rig.ask("post_settings", risky.clone(), &[]).await;
        assert_eq!(reply.status, Status::Failed, "{risky}");
        assert_eq!(rig.engine.settings().unwrap(), before, "{risky}");
    }
    let none = json!({ "launch_delay_seconds": 0 });
    rig.ask("post_settings", none, &[]).await;
    assert_eq!(
        rig.engine.settings().unwrap().launch.delay,
        Duration::from_secs(1)
    );
    let harmless = json!({ "hide_usernames": true, "launch_delay_seconds": 20 });
    assert_eq!(
        rig.ask("post_settings", harmless, &[]).await.status,
        Status::Ok
    );
    let after = rig.engine.settings().unwrap();
    assert!(after.general.hide_usernames);
    assert_eq!(after.launch.delay, Duration::from_secs(20));
}

#[tokio::test]
async fn every_action_answers_as_its_permission_says() {
    let rig = Rig::new(&[], false).await;
    for (name, _, needs) in ACTIONS {
        let reply = rig.ask(name, json!({}), &[1]).await;
        let refused = reply.detail == "This PC does not allow that action.";
        assert_eq!(refused, !matches!(needs, Needs::Nothing), "{name}");
    }
    let unknown = rig.ask("run_program", json!({}), &[]).await;
    assert_eq!(unknown.status, Status::Ignored);

    let rig = Rig::new(&EVERY_SCOPE, false).await;
    for (action, payload, users, status) in [
        ("get_accounts", Value::Null, vec![], Status::Ok),
        ("get_settings", Value::Null, vec![], Status::Ok),
        ("get_status", Value::Null, vec![], Status::Ok),
        // This engine has no clients, scripts or schedules.
        ("get_instances", Value::Null, vec![], Status::Failed),
        ("quit_roblox", Value::Null, vec![], Status::Failed),
        (
            "switch_account",
            json!({ "group": "Default" }),
            vec![],
            Status::Failed,
        ),
        ("switch_account", json!({}), vec![], Status::Failed),
        // No group has that name, then both forms at once.
        (
            "switch_account",
            json!({ "launch": "nobody" }),
            vec![],
            Status::Failed,
        ),
        (
            "switch_account",
            json!({ "group": "Default", "launch": "Default" }),
            vec![],
            Status::Failed,
        ),
        (
            "post_scripts",
            json!({ "name": "a", "content": "x" }),
            vec![],
            Status::Failed,
        ),
        (
            "delete_script",
            json!({ "name": "a" }),
            vec![],
            Status::Failed,
        ),
        (
            "post_cookies",
            json!({ "cookies": ["FAKE-COOKIE-2"] }),
            vec![],
            Status::Ok,
        ),
        (
            "post_cookies",
            json!({ "cookies": ["FAKE-BAD"] }),
            vec![],
            Status::Failed,
        ),
        ("refresh_sessions", Value::Null, vec![], Status::Ok),
        ("clear_restricted_cookies", Value::Null, vec![], Status::Ok),
        ("delete_cookie", Value::Null, vec![], Status::Failed),
        ("delete_cookie", Value::Null, vec![2], Status::Ok),
    ] {
        let reply = rig.ask(action, payload, &users).await;
        assert_eq!(reply.status, status, "{action}: {}", reply.detail);
        assert!(!reply.detail.to_string().contains("FAKE-"), "{action}");
    }
    assert_eq!(rig.engine.accounts().unwrap().len(), 1);
}

#[tokio::test]
async fn turning_the_channel_off_counts_at_once() {
    let rig = Rig::new(&EVERY_SCOPE, true).await;
    let mut settings = rig.engine.settings().unwrap();
    // Another address than the one accepted.
    settings.remote.endpoint = "https://elsewhere.example".to_owned();
    rig.engine.set_settings(settings).await.unwrap();
    for action in ["get_status", "restart_pc", "get_cookies"] {
        let reply = rig.ask(action, Value::Null, &[1]).await;
        assert_eq!(reply.status, Status::Failed, "{action}");
    }
    assert!(rig.power.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn notes_and_custom_fields_are_not_listed() {
    let rig = Rig::new(&[], false).await;
    let id = rig.engine.accounts().unwrap()[0].id;
    rig.engine
        .edit_account(id, |account| {
            account.description = "FAKE-NOTE".to_owned();
            account.fields.insert("Password".into(), "FAKE-NOTE".into());
        })
        .await
        .unwrap();
    let listed = rig.ask("get_accounts", Value::Null, &[]).await;
    assert_eq!(listed.detail[0]["username"], "one");
    assert!(!listed.detail.to_string().contains("FAKE-NOTE"));
}

#[tokio::test]
async fn a_group_is_launched_with_the_manage_permission() {
    let rig = Rig::new(&[], false).await;
    let payload = json!({ "launch": "Default" });
    let refused = rig.ask("switch_account", payload, &[]).await;
    assert_eq!(refused.detail, "This PC does not allow that action.");

    let rig = Rig::with_clients(&[RemoteScope::Manage]).await;
    let unknown = rig
        .ask("switch_account", json!({ "launch": "nobody" }), &[])
        .await;
    assert_eq!(unknown.status, Status::Failed);
    assert_eq!(unknown.detail, "That group no longer exists.");
    let account = rig.engine.accounts().unwrap()[0].id;
    let target = JoinTarget::Place {
        place: PlaceId(1234),
    };
    let mut config = rig.engine.grouping().unwrap().config_or_default("Default");
    config.places.insert(account, target);
    rig.engine.save_group_config(config).await.unwrap();
    let known = rig
        .ask("switch_account", json!({ "launch": "Default" }), &[])
        .await;
    assert_eq!(known.status, Status::Ok, "{}", known.detail);
    let extra = json!({ "launch": "Default", "session": "x" });
    let extra = rig.ask("switch_account", extra, &[]).await;
    assert_eq!(extra.detail, "The payload is not right for this action.");
}
