//! The settings reaching the services, with every outside part replaced.

use std::io;
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use ram_core::groups::GroupConfig;
use ram_core::mock::{MemoryVault, MockApi};
use ram_core::traits::{ImportPreview, LegacyImporter, Vault, VaultData, VaultKey};
use ram_core::{Explanation, SecretString, VaultError};
use ram_engine::{Engine, Store};
use ram_update::Installed;
use tokio::runtime::Runtime;

use super::autostart::Autostart;
use super::shell::tests::FakeDesktop;
use super::shell::{Action, DesktopEvent, Tray};
use super::{ApiServer, ApiStatus, Found, Source, UpdateState};
use crate::app::{App, NoticeAction, Phase, Platform, Tab};
use crate::theme;

struct NoImport;

impl LegacyImporter for NoImport {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

#[derive(Default)]
struct FakeRunKey(Mutex<Option<String>>);

impl Autostart for FakeRunKey {
    fn current(&self) -> io::Result<Option<String>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn set(&self, command: Option<&str>) -> io::Result<()> {
        *self.0.lock().unwrap() = command.map(str::to_owned);
        Ok(())
    }
}

/// Offers 9.9.9 unless it is skipped.
#[derive(Default)]
struct FakeSource {
    checks: AtomicUsize,
    installs: AtomicUsize,
}

#[async_trait]
impl Source for FakeSource {
    async fn check(&self, skipped: Option<String>) -> Result<Found, Explanation> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        Ok(if skipped.as_deref() == Some("9.9.9") {
            Found::Nothing
        } else {
            Found::Offer {
                version: "9.9.9".to_owned(),
                notes: "Notes".to_owned(),
            }
        })
    }
    async fn install(&self) -> Result<Installed, Explanation> {
        self.installs.fetch_add(1, Ordering::SeqCst);
        Ok(Installed::RestartNeeded)
    }
}

struct Rig {
    app: App,
    desktop: Arc<FakeDesktop>,
    run_key: Arc<FakeRunKey>,
    source: Arc<FakeSource>,
    folder: tempfile::TempDir,
    // Dropped last.
    _runtime: Runtime,
}

impl Rig {
    fn new(change: impl FnOnce(&mut VaultData)) -> Self {
        let runtime = Runtime::new().unwrap();
        let mut data = VaultData::default();
        data.settings.general.show_presence = false;
        data.settings.general.check_for_updates = false;
        change(&mut data);
        let vault = MemoryVault::default();
        vault.save(&data, &VaultKey::WindowsUser).unwrap();
        let engine = {
            let _inside = runtime.enter();
            let store = Store::new(Arc::new(vault));
            Engine::new(store, Arc::new(MockApi::default()), Arc::new(NoImport))
        };
        let platform = Platform {
            clipboard: Box::new(|| None),
            pick_file: Arc::new(|| None),
            pick_script_file: Arc::new(|| None),
            pick_cookie_file: Arc::new(|| None),
            browser: None,
            copy_secret: Arc::new(|_: &str| true),
            clear_secret: Arc::new(|_: &str| true),
            show_folder: Arc::new(|| {}),
        };
        let mut app = App::new(engine, runtime.handle().clone(), platform);
        let folder = tempfile::tempdir().unwrap();
        let desktop = Arc::new(FakeDesktop::default());
        let run_key = Arc::new(FakeRunKey::default());
        let source = Arc::new(FakeSource::default());
        let poster = app.background.poster.clone();
        app.services.api = Some(ApiServer::new(
            Arc::clone(&app.engine),
            runtime.handle(),
            folder.path().join("audit.log"),
            move |status| {
                poster.post(crate::background::update(move |app| {
                    app.on_api_status(status);
                }));
            },
        ));
        app.services.desktop = Some(desktop.clone());
        app.services.autostart = Some((run_key.clone(), r"C:\x\app.exe".into()));
        app.services.updates = Some(source.clone());
        app.services.data_folder = Some(folder.path().to_owned());
        let mut rig = Self {
            app,
            desktop,
            run_key,
            source,
            folder,
            _runtime: runtime,
        };
        rig.wait(|rig| matches!(rig.app.phase, Phase::Open));
        rig
    }

    fn wait(&mut self, done: impl Fn(&Self) -> bool) {
        for _ in 0..1000 {
            self.app.drain();
            if done(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the app did not get there");
    }

    fn settle(&mut self) {
        self.wait(|rig| rig.app.background.busy.load(Ordering::SeqCst) == 0);
        self.app.drain();
    }
}

#[test]
fn switching_the_settings_starts_and_stops_what_they_name() {
    let mut rig = Rig::new(|data| {
        data.grouping.configs.push(GroupConfig {
            group: "Farm".to_owned(),
            hotkey: Some("Ctrl+Alt+1".to_owned()),
            ..GroupConfig::default()
        });
        // Nobody is in this one, so the tray does not offer it.
        data.grouping.config_mut("Empty");
        data.accounts.push(ram_core::AccountRecord {
            account: ram_core::Account {
                group: "Farm".to_owned(),
                ..ram_core::Account::default()
            },
            cookie: None,
            password: None,
        });
    });
    rig.settle();
    assert_eq!(
        *rig.desktop.keys.lock().unwrap().last().unwrap(),
        [(
            Action::Launch("Farm".to_owned()),
            super::hotkeys::parse("Ctrl+Alt+1").unwrap()
        )]
    );
    assert_eq!(*rig.run_key.0.lock().unwrap(), None);
    assert_eq!(rig.app.services.api_status, ApiStatus::Off);
    let ctx = egui::Context::default();
    rig.app.tick_services(&ctx);
    assert!(rig.desktop.trays.lock().unwrap().is_empty());

    rig.app.editing.general.start_with_windows = true;
    rig.app.editing.general.minimise_to_tray = true;
    rig.app.editing.api.enabled = true;
    rig.app.editing.api.port = 0;
    rig.app.commit_settings();
    rig.wait(|rig| matches!(rig.app.services.api_status, ApiStatus::Listening(_)));
    rig.settle();
    let ApiStatus::Listening(address) = rig.app.services.api_status else {
        unreachable!();
    };
    assert!(address.ip().is_loopback());
    assert!(rig.app.services.page.has_token);
    assert!(rig.run_key.0.lock().unwrap().is_some());
    rig.app.tick_services(&ctx);
    let expected = Tray {
        groups: vec!["Farm".to_owned()],
        running: 0,
        status: "0 running, 1/1 ok".to_owned(),
    };
    assert_eq!(
        *rig.desktop.trays.lock().unwrap().last().unwrap(),
        Some(expected)
    );

    rig.app.editing.general.start_with_windows = false;
    rig.app.editing.general.minimise_to_tray = false;
    rig.app.editing.api.enabled = false;
    rig.app.commit_settings();
    rig.wait(|rig| rig.app.services.api_status == ApiStatus::Off);
    rig.settle();
    assert!(TcpStream::connect_timeout(&address, Duration::from_millis(500)).is_err());
    assert_eq!(*rig.run_key.0.lock().unwrap(), None);
    rig.app.tick_services(&ctx);
    assert_eq!(*rig.desktop.trays.lock().unwrap().last().unwrap(), None);
}

#[test]
fn a_taken_port_is_reported_and_can_be_tried_again() {
    let holder = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = holder.local_addr().unwrap().port();
    let mut rig = Rig::new(|data| {
        data.settings.api.enabled = true;
        data.settings.api.port = port;
    });
    rig.wait(|rig| matches!(rig.app.services.api_status, ApiStatus::Failed(_)));
    drop(holder);
    rig.app.retry_api();
    rig.wait(|rig| matches!(rig.app.services.api_status, ApiStatus::Listening(_)));
}

#[test]
fn an_update_waits_for_a_press_and_a_skipped_one_is_not_offered_again() {
    let mut rig = Rig::new(|data| data.settings.general.check_for_updates = true);
    rig.wait(|rig| matches!(rig.app.services.update, UpdateState::Available { .. }));
    rig.settle();
    assert!(
        rig.app
            .notices
            .iter()
            .any(|n| n.action == Some(NoticeAction::Update))
    );
    assert!(rig.folder.path().join("update-check").exists());
    assert_eq!(rig.source.installs.load(Ordering::SeqCst), 0);

    // Not again the same day.
    let checks = rig.source.checks.load(Ordering::SeqCst);
    rig.app.check_for_updates(false);
    rig.settle();
    assert_eq!(rig.source.checks.load(Ordering::SeqCst), checks);

    rig.app.skip_update();
    rig.settle();
    assert_eq!(
        rig.app.settings.general.skipped_version.as_deref(),
        Some("9.9.9")
    );
    std::fs::remove_file(rig.folder.path().join("update-check")).unwrap();
    rig.app.check_for_updates(false);
    rig.settle();
    assert_eq!(rig.app.services.update, UpdateState::UpToDate);

    // The button offers it all the same.
    rig.app.check_for_updates(true);
    rig.settle();
    rig.app.install_update();
    rig.wait(|rig| rig.app.may_close);
    assert_eq!(rig.source.installs.load(Ordering::SeqCst), 1);
    assert!(rig.app.services.restart.load(Ordering::SeqCst));
}

#[test]
fn exit_from_the_tray_asks_the_window_to_close() {
    let mut rig = Rig::new(|data| data.settings.general.minimise_to_tray = true);
    let ctx = egui::Context::default();
    rig.app.on_desktop(DesktopEvent::Exit);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        rig.app.tick_services(ui.ctx());
    });
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
    assert!(commands.contains(&egui::ViewportCommand::Close));
    // Nothing paints in this test.
    output.textures_delta.clear();
}

/// The rig in a window, for what is only seen or typed there.
fn window(rig: Rig) -> Harness<'static, Rig> {
    let mut fonts = false;
    Harness::builder()
        .with_size(egui::vec2(1180.0, 900.0))
        .build_ui_state(
            move |ui, rig: &mut Rig| {
                if !std::mem::replace(&mut fonts, true) {
                    theme::install_fonts(ui.ctx());
                    return;
                }
                rig.app.drain();
                rig.app.draw(ui);
            },
            rig,
        )
}

fn until(harness: &mut Harness<'_, Rig>, done: impl Fn(&Rig) -> bool) {
    for _ in 0..1000 {
        harness.step();
        if done(harness.state()) {
            harness.step();
            harness.step();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the window did not get there");
}

#[test]
fn a_webhook_is_typed_with_the_keyboard_and_never_shown_again() {
    let mut harness = window(Rig::new(|_| {}));
    harness.state_mut().app.open_settings(Tab::Notifications);
    harness.step();
    harness.step();
    for (typed, saved) in [
        ("https://example.com/FAKE-HOOK", false),
        ("https://discord.com/api/webhooks/1/FAKE-HOOK", true),
    ] {
        harness.state_mut().app.services.page.webhook.clear();
        harness.step();
        harness.get_by_label("Webhook address").focus();
        harness.step();
        harness.get_by_label("Webhook address").type_text(typed);
        harness.step();
        // Not read out while it is typed.
        let field = harness.get_by_label("Webhook address");
        let read_out = field.accesskit_node().value().unwrap_or_default();
        assert!(!read_out.contains("FAKE"));
        harness.key_press(egui::Key::Enter);
        until(&mut harness, |rig| {
            rig.app.background.busy.load(Ordering::SeqCst) == 0
                && (rig.app.services.page.webhook_error.is_some()
                    || rig.app.services.page.has_webhook)
        });
        let rig = harness.state();
        assert_eq!(rig.app.engine.has_discord_webhook().unwrap(), saved);
        assert_eq!(rig.app.settings.notifications.discord, saved);
        let refused = harness.query_by_label_contains("A Discord webhook starts with");
        assert_eq!(refused.is_some(), !saved);
    }
    assert!(harness.state().app.services.page.webhook.0.is_empty());
    assert!(harness.query_by_label_contains("FAKE-HOOK").is_none());
}

#[test]
fn the_token_is_copied_and_replaced_only_on_a_press() {
    let mut rig = Rig::new(|data| {
        data.settings.api.enabled = true;
        data.settings.api.port = 0;
    });
    let copied = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&copied);
    rig.app.services.copy = Some(Arc::new(move |secret| {
        into.lock().unwrap().push(secret.expose().to_owned());
        true
    }));
    rig.wait(|rig| matches!(rig.app.services.api_status, ApiStatus::Listening(_)));
    let mut harness = window(rig);
    harness.state_mut().app.open_settings(Tab::LocalApi);
    harness.step();
    harness.step();
    let settled = |rig: &Rig| rig.app.background.busy.load(Ordering::SeqCst) == 0;
    let token = |harness: &Harness<'_, Rig>| {
        let token = harness.state().app.engine.api_token().unwrap().unwrap();
        token.expose().to_owned()
    };
    let first = token(&harness);

    for button in ["Copy the token", "Show the token"] {
        harness.get_by_label(button).focus();
        harness.step();
        harness.key_press(egui::Key::Enter);
        until(&mut harness, settled);
    }
    assert_eq!(*copied.lock().unwrap(), std::slice::from_ref(&first));
    assert!(harness.query_by_label_contains(&first).is_none());
    assert!(harness.query_by_label("Hide the token").is_some());

    harness.get_by_label("New token").click();
    until(&mut harness, settled);
    let second = token(&harness);
    assert_ne!(first, second);
    let shown = harness.state().app.services.page.token.as_ref();
    assert_eq!(shown.map(|t| t.expose().as_str()), Some(second.as_str()));

    // Leaving the page hides it again.
    harness.state_mut().app.open_settings(Tab::About);
    assert!(harness.state().app.services.page.token.is_none());
}

#[test]
fn an_empty_window_title_rule_is_not_saved() {
    let mut rig = Rig::new(|_| {});
    rig.app.editing.watch.close_unless_title = Some("  ".to_owned());
    rig.app.editing.watch.close_at_home = true;
    rig.app.commit_settings();
    rig.settle();
    let saved = rig.app.engine.settings().unwrap().watch;
    assert!(saved.close_at_home);
    assert_eq!(saved.close_unless_title, None);
}
