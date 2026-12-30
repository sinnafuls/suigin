use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ram_core::mock::{MemoryVault, MockApi};
use ram_core::traits::{Vault, VaultData, VaultKey};
use ram_core::{Account, AccountRecord};
use ram_engine::{Engine, Store};
use ram_vault::{FileVault, LegacyFiles};
use tokio::runtime::Runtime;

use crate::app::{App, Phase, Platform};
use crate::theme;

struct Rig {
    // Dropped before the runtime it uses.
    harness: Harness<'static, App>,
    runtime: Runtime,
}

impl Rig {
    fn open(vault: Arc<dyn Vault>) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        let engine = {
            let _inside = runtime.enter();
            let store = Store::new(vault);
            Engine::new(
                store,
                Arc::new(MockApi::default()),
                Arc::new(LegacyFiles::new()),
            )
        };
        let clipboard = Arc::new(Mutex::new(String::new()));
        let platform = Platform {
            clipboard: Box::new(move || Some(clipboard.lock().unwrap().as_str().into())),
            pick_file: Arc::new(|| None),
            pick_script_file: Arc::new(|| None),
            pick_cookie_file: Arc::new(|| None),
            browser: None,
            copy_secret: Arc::new(|_: &str| true),
            clear_secret: Arc::new(|_: &str| true),
            show_folder: Arc::new(|| {}),
        };
        let app = App::new(engine, runtime.handle().clone(), platform);
        let mut fonts = false;
        let harness = Harness::builder()
            .with_size(egui::vec2(820.0, 480.0))
            .build_ui_state(
                move |ui, app: &mut App| {
                    if !std::mem::replace(&mut fonts, true) {
                        theme::install_fonts(ui.ctx());
                        return;
                    }
                    app.drain();
                    app.draw(ui);
                },
                app,
            );
        Self { harness, runtime }
    }

    fn turn(&mut self) {
        self.runtime.block_on(async {
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
        });
        self.harness.step();
    }

    fn wait(&mut self, done: impl Fn(&App) -> bool) {
        for _ in 0..3000 {
            self.turn();
            let app = self.harness.state();
            if done(app) && app.background.busy.load(Ordering::SeqCst) == 0 {
                self.turn();
                self.turn();
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the app did not reach the expected state");
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.step();
        self.harness.step();
    }

    /// Tabs to the control and presses Enter.
    fn enter_on(&mut self, label: &str) {
        for _ in 0..20 {
            self.harness.key_press_modifiers(Modifiers::NONE, Key::Tab);
            self.harness.step();
            let focused = self
                .harness
                .query_all_by_label_contains(label)
                .any(|node| node.is_focused());
            if focused {
                self.harness
                    .key_press_modifiers(Modifiers::NONE, Key::Enter);
                self.harness.step();
                self.harness.step();
                return;
            }
        }
        panic!("the keyboard did not reach {label}");
    }
}

/// A folder whose account file is gone, with one backup of one account.
fn lost() -> (tempfile::TempDir, Arc<FileVault>) {
    let folder = tempfile::tempdir().unwrap();
    let vault = FileVault::new(folder.path().to_path_buf());
    let data = VaultData {
        accounts: vec![AccountRecord {
            account: Account {
                username: "zz_kept".into(),
                ..Account::default()
            },
            cookie: Some("FAKE-COOKIE".into()),
            password: None,
        }],
        ..VaultData::default()
    };
    for _ in 0..2 {
        vault.save(&data, &VaultKey::WindowsUser).unwrap();
    }
    std::fs::remove_file(folder.path().join("vault.ram")).unwrap();
    (folder, Arc::new(vault))
}

fn on_the_damaged_screen(app: &App) -> bool {
    matches!(app.phase, Phase::Damaged(_)) && app.backups.is_some()
}

#[test]
fn a_missing_file_is_restored_from_a_backup_with_the_keyboard() {
    let (_folder, vault) = lost();
    let mut rig = Rig::open(vault.clone());
    rig.wait(on_the_damaged_screen);
    rig.enter_on("Restore the copy from");
    rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
    let saved = vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.accounts[0].account.username, "zz_kept");
}

#[test]
fn starting_over_takes_two_presses_and_keeps_the_backups() {
    let (folder, vault) = lost();
    let mut rig = Rig::open(vault.clone());
    rig.wait(on_the_damaged_screen);
    rig.enter_on("Start a new account file");
    assert!(!folder.path().join("vault.ram").exists());
    assert_eq!(vault.backups().unwrap().len(), 1);
    rig.turn();
    rig.click("Start with no accounts");
    rig.wait(|app| matches!(app.phase, Phase::Create(_)));
    let aside = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains("backups-set-aside-"))
        .unwrap();
    assert_eq!(std::fs::read_dir(aside).unwrap().count(), 1);
}

#[test]
fn a_failed_unlock_offers_the_saved_copies() {
    let vault = Arc::new(MemoryVault::default());
    let key = VaultKey::Password("FAKE-PASS".into());
    vault.save(&VaultData::default(), &key).unwrap();
    let mut rig = Rig::open(vault);
    rig.wait(|app| matches!(app.phase, Phase::Unlock(_)));
    if let Phase::Unlock(gate) = &mut rig.harness.state_mut().phase {
        "FAKE-WRONG".clone_into(&mut gate.password.0);
    }
    rig.turn();
    rig.click("Unlock");
    rig.wait(|app| matches!(&app.phase, Phase::Unlock(gate) if gate.error.is_some()));
    rig.click("Use a saved copy");
    rig.wait(on_the_damaged_screen);
    rig.harness.get_by_label("Go back to a saved copy");
}

#[test]
fn a_file_that_cannot_be_read_can_be_replaced_by_a_saved_copy() {
    let (folder, vault) = lost();
    // Windows refuses to open a folder as a file.
    std::fs::create_dir(folder.path().join("vault.ram")).unwrap();
    let mut rig = Rig::open(vault);
    rig.wait(|app| matches!(app.phase, Phase::CheckFailed { .. }));
    rig.click("Use a saved copy");
    rig.wait(on_the_damaged_screen);
    rig.enter_on("Restore the copy from");
    rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
}

#[test]
fn copies_that_cannot_be_listed_are_not_called_missing() {
    let (folder, vault) = lost();
    std::fs::write(folder.path().join("vault.ram"), b"FAKE damage").unwrap();
    let backups = folder.path().join("backups");
    std::fs::rename(&backups, folder.path().join("elsewhere")).unwrap();
    std::fs::write(&backups, b"not a folder").unwrap();
    let mut rig = Rig::open(vault);
    rig.wait(on_the_damaged_screen);
    let shows = |rig: &Rig, words| rig.harness.query_all_by_label_contains(words).count() > 0;
    assert!(shows(&rig, "could not be listed"));
    assert!(!shows(&rig, "There is no saved copy"));
}
