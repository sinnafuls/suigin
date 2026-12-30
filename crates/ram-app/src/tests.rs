use std::collections::HashSet;
use std::path::Path;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{self, Shape};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use ram_core::mock::{MemoryVault, MockApi};
use ram_core::quick_login::OfferStatus;
use ram_core::traits::{Backup, ImportPreview, LegacyImporter, Vault, VaultData, VaultKey};
use ram_core::{Account, AccountId, AccountRecord, ApiError, SecretString, UserId, VaultError};
use ram_engine::{Engine, Store};
use time::OffsetDateTime;
use tokio::runtime::Runtime;

use crate::account_list::{
    DropTarget, Row, Selection, ViewSort, aged, alphabetical, drop_accounts, rows, shown_name,
};
use crate::app::{App, Phase, Platform, Tab};
use crate::dialog::{Dialog, ImportStep, Risk};
use crate::draft::Draft;
use crate::quick_login::{APPROVE_AFTER, AddStep, POLL_EVERY, Step};
use crate::theme;

mod access;
mod browser_links;
mod chaos;
mod check_all;
mod finished;
mod history;
mod join;
mod power;
mod privacy;
mod refused;
mod remote;
mod safety;
mod screens_games;
mod screens_presets;
mod scripts;
mod settings_search;
mod signin_list;
mod states;
mod transfer;

#[derive(Default)]
struct FlakyVault {
    inner: MemoryVault,
    broken: AtomicBool,
    damaged: AtomicBool,
    saves: AtomicUsize,
    /// Refuses every save once a backup was read back.
    breaks_after_backup: AtomicBool,
}

impl Vault for FlakyVault {
    fn write_export(
        &self,
        file: &Path,
        records: &[AccountRecord],
        password: &SecretString,
    ) -> Result<(), VaultError> {
        self.inner.write_export(file, records, password)
    }
    fn read_export(
        &self,
        file: &Path,
        password: &SecretString,
    ) -> Result<Vec<AccountRecord>, VaultError> {
        self.inner.read_export(file, password)
    }
    fn exists(&self) -> bool {
        self.inner.exists()
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        if self.damaged.load(Ordering::SeqCst) {
            return Err(VaultError::Corrupt("not an account file"));
        }
        self.inner.needs_password()
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open(key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(VaultError::VerifyFailed);
        }
        self.saves.fetch_add(1, Ordering::SeqCst);
        self.inner.save(data, key)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        self.inner.backups()
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        let read = self.inner.open_backup(name, key);
        if self.breaks_after_backup.load(Ordering::SeqCst) {
            self.broken.store(true, Ordering::SeqCst);
        }
        read
    }
}

/// Offers one new account, with every risky setting on.
struct FakeImporter;

impl LegacyImporter for FakeImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        let mut preview = ImportPreview::default();
        preview
            .data
            .accounts
            .push(record(900, "zz_imported", "", "Default"));
        let settings = &mut preview.data.settings;
        settings.launch.multi_instance = true;
        settings.launch.multi_instance_risk_accepted = true;
        settings.launch.hold_client_cookie_file = true;
        settings.api.enabled = true;
        settings.general.auto_refresh_cookies = true;
        settings.general.auto_refresh_risk_accepted = true;
        settings.general.show_presence = false;
        Ok(preview)
    }
}

fn record(user: u64, name: &str, alias: &str, group: &str) -> AccountRecord {
    AccountRecord {
        account: Account {
            user_id: UserId(user),
            username: name.to_owned(),
            display_name: Some(format!("{name}_display")),
            alias: alias.to_owned(),
            group: group.to_owned(),
            ..Account::default()
        },
        cookie: Some(format!("FAKE-COOKIE-{user}").into()),
        password: None,
    }
}

fn sample() -> Vec<AccountRecord> {
    vec![
        record(1001, "zz_alpha", "Bank", "2 Trading"),
        record(1002, "zz_bravo", "", "1 Main"),
        record(1003, "zz_charlie", "my zz_charlie alt", "1 Main"),
        record(1004, "zz_delta", "", "Default"),
    ]
}

struct Rig {
    // Dropped before the runtime it uses.
    harness: Harness<'static, App>,
    api: Arc<MockApi>,
    vault: Arc<FlakyVault>,
    clipboard: Arc<Mutex<String>>,
    runtime: Runtime,
}

impl Rig {
    fn new() -> Self {
        let vault = Arc::new(FlakyVault::default());
        let mut data = VaultData {
            accounts: sample(),
            ..VaultData::default()
        };
        // Keeps background presence calls out of the call log.
        data.settings.general.show_presence = false;
        // And the picture lookups.
        data.settings.general.show_images = false;
        vault.save(&data, &VaultKey::WindowsUser).unwrap();
        let mut rig = Self::open(vault);
        rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
        rig
    }

    /// Like `new`, with one script host folder approved.
    fn with_host() -> Self {
        let vault = Arc::new(FlakyVault::default());
        let mut data = VaultData {
            accounts: sample(),
            ..VaultData::default()
        };
        data.settings.general.show_presence = false;
        data.settings.general.show_images = false;
        let root = std::env::temp_dir().join("suigin-test-host");
        let folder = root.join("autoexec");
        std::fs::create_dir_all(&folder).unwrap();
        data.settings
            .scripts
            .hosts
            .push(ram_core::scripts::ScriptHost {
                kind: ram_core::scripts::HostKind::Custom,
                root,
                autoexec: vec![folder],
                workspace: None,
                exe: None,
            });
        vault.save(&data, &VaultKey::WindowsUser).unwrap();
        let mut rig = Self::open(vault);
        rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
        rig
    }

    fn open(vault: Arc<FlakyVault>) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            // The region lookup of the tests is a server on this PC.
            .enable_io()
            .start_paused(true)
            .build()
            .unwrap();
        let mut api = MockApi::default();
        for record in sample() {
            let cookie = record.cookie.unwrap();
            let account = record.account;
            api = api.with_user(cookie.expose(), account.user_id.0, &account.username);
            // As it would be pasted.
            let pasted = format!("_|WARNING:-{}", cookie.expose());
            api = api.with_user(&pasted, account.user_id.0, &account.username);
        }
        let api = Arc::new(api);
        let clipboard = Arc::new(Mutex::new(String::new()));
        let engine = {
            let _inside = runtime.enter();
            let store = Store::new(vault.clone());
            Engine::new(store, api.clone(), Arc::new(FakeImporter))
        };
        let text = Arc::clone(&clipboard);
        let platform = Platform {
            clipboard: Box::new(move || Some(text.lock().unwrap().as_str().into())),
            pick_file: Arc::new(|| None),
            pick_script_file: Arc::new(|| None),
            pick_cookie_file: Arc::new(|| None),
            browser: None,
            copy_secret: Arc::new({
                let clipboard = Arc::clone(&clipboard);
                move |text: &str| {
                    text.clone_into(&mut clipboard.lock().unwrap());
                    true
                }
            }),
            clear_secret: Arc::new({
                let clipboard = Arc::clone(&clipboard);
                move |text: &str| {
                    let mut now = clipboard.lock().unwrap_or_else(PoisonError::into_inner);
                    if *now == text {
                        now.clear();
                    }
                    true
                }
            }),
            show_folder: Arc::new(|| {}),
        };
        let app = App::new(engine, runtime.handle().clone(), platform);
        let mut fonts = false;
        let harness = Harness::builder()
            .with_size(egui::vec2(1100.0, 700.0))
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
        Self {
            harness,
            api,
            vault,
            clipboard,
            runtime,
        }
    }

    fn app(&mut self) -> &mut App {
        self.harness.state_mut()
    }

    /// Lets background work run without moving the clock.
    fn turn(&mut self) {
        self.runtime.block_on(async {
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
        });
        self.harness.step();
    }

    fn settle(&mut self) {
        self.wait(|app| app.background.busy.load(Ordering::SeqCst) == 0);
    }

    fn wait(&mut self, done: impl Fn(&App) -> bool) {
        for _ in 0..3000 {
            self.turn();
            if done(self.harness.state()) {
                self.turn();
                self.turn();
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the app did not reach the expected state");
    }

    fn advance(&mut self, by: Duration) {
        self.runtime.block_on(tokio::time::advance(by));
        for _ in 0..5 {
            self.turn();
        }
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.step();
        self.harness.step();
    }

    /// Long enough on the UI clock for Approve to come alive.
    fn past_the_pause(&mut self) {
        let now = |rig: &Self| rig.harness.ctx.input(|i| i.time);
        let from = now(self);
        while now(self) - from <= APPROVE_AFTER {
            self.harness.step();
        }
    }

    fn shows(&self, label: &str) -> bool {
        self.harness
            .query_all_by_label_contains(label)
            .next()
            .is_some()
    }

    fn id(&self, at: usize) -> AccountId {
        self.harness.state().accounts[at].id
    }

    fn count(&self, call: &str) -> usize {
        self.api.calls().iter().filter(|c| **c == call).count()
    }

    /// Everything painted on screen.
    fn painted(&self) -> String {
        fn collect(shape: &Shape, out: &mut String) {
            match shape {
                Shape::Text(text) => {
                    out.push_str(text.galley.text());
                    out.push('\n');
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let mut out = String::new();
        for clipped in &self.harness.output().shapes {
            collect(&clipped.shape, &mut out);
        }
        out
    }

    fn quick_login(&mut self, clipboard: &str) {
        *self.clipboard.lock().unwrap() = clipboard.to_owned();
        let id = self.id(0);
        self.app().open_quick_login(id);
        self.harness.step();
        self.harness.step();
    }

    fn type_code(&mut self, code: &str) {
        match &mut self.app().dialog {
            Some(Dialog::QuickLogin(dialog)) => dialog.code.0 = code.to_owned(),
            _ => panic!("no Quick Log In dialog"),
        }
        self.harness.step();
    }

    fn step_of_quick_login(&self) -> &Step {
        match &self.harness.state().dialog {
            Some(Dialog::QuickLogin(dialog)) => &dialog.step,
            _ => panic!("no Quick Log In dialog"),
        }
    }

    fn step_of_add(&self) -> &AddStep {
        match &self.harness.state().dialog {
            Some(Dialog::AddAccount(dialog)) => &dialog.step,
            _ => panic!("no add-account dialog"),
        }
    }
}

fn waiting_for_code(app: &App) -> bool {
    matches!(&app.dialog, Some(Dialog::AddAccount(d)) if matches!(d.step, AddStep::Waiting { .. }))
}

// ------------------------------------------------------------- Quick Log In

#[test]
fn stale_clipboard_text_is_not_used_and_sends_nothing() {
    let mut rig = Rig::new();
    for stale in ["https://example.invalid/x", "1234567", "hello world", ""] {
        rig.quick_login(stale);
        match &rig.app().dialog {
            Some(Dialog::QuickLogin(dialog)) => {
                assert_eq!(dialog.code.0, "");
                assert!(!dialog.from_clipboard);
            }
            _ => panic!("no dialog"),
        }
    }
    rig.settle();
    assert!(rig.api.calls().is_empty(), "{:?}", rig.api.calls());
}

#[test]
fn a_clipboard_code_fills_the_field_but_sends_nothing() {
    let mut rig = Rig::new();
    rig.quick_login("  Ab12Cd\r\n");
    match &rig.app().dialog {
        Some(Dialog::QuickLogin(dialog)) => assert_eq!(dialog.code.0, "Ab12Cd"),
        _ => panic!("no dialog"),
    }
    rig.advance(Duration::from_secs(600));
    assert!(rig.api.calls().is_empty(), "{:?}", rig.api.calls());
    assert!(rig.shows("Never enter a code someone else gave you"));
}

#[test]
fn a_failed_lookup_keeps_the_dialog_and_a_second_code_works() {
    let mut rig = Rig::new();
    rig.quick_login("");
    rig.api.fail_next(ApiError::CodeInvalidOrExpired);
    rig.type_code("BADBAD");
    rig.click("Look up code");
    rig.settle();
    assert!(matches!(rig.step_of_quick_login(), Step::Enter));
    assert!(rig.shows("Get a new code on the other device"));

    rig.type_code("GOOD12");
    rig.click("Look up code");
    rig.settle();
    assert!(rig.shows("Fake device"));
    assert!(rig.shows("Nowhere"));
    rig.past_the_pause();
    rig.click("Approve");
    rig.settle();
    assert!(matches!(rig.step_of_quick_login(), Step::Approved));
    assert_eq!(rig.api.calls(), ["look_up", "look_up", "approve"]);
}

#[test]
fn declining_never_approves() {
    let mut rig = Rig::new();
    rig.quick_login("FAKE12");
    rig.click("Look up code");
    rig.settle();
    rig.click("Decline");
    rig.app().approve();
    rig.settle();
    assert!(matches!(rig.step_of_quick_login(), Step::Declined));
    assert_eq!(rig.count("approve"), 0);
}

#[test]
fn double_clicks_send_one_request() {
    let mut rig = Rig::new();
    rig.quick_login("FAKE12");
    // Two clicks before the next frame.
    rig.harness.get_by_label("Look up code").click();
    rig.harness.get_by_label("Look up code").click();
    rig.harness.step();
    rig.app().look_up();
    rig.settle();
    assert_eq!(rig.count("look_up"), 1);

    rig.past_the_pause();
    rig.harness.get_by_label("Approve").click();
    rig.harness.get_by_label("Approve").click();
    rig.harness.step();
    rig.app().approve();
    rig.settle();
    assert_eq!(rig.count("approve"), 1);
}

// ---------------------------------------------------------------- adding

fn start_add(rig: &mut Rig, states: &[OfferStatus]) {
    rig.api.offer_states.lock().unwrap().extend(states.to_vec());
    rig.app().open_add_account();
    rig.wait(waiting_for_code);
}

#[test]
fn an_offer_is_polled_every_four_seconds_until_validated() {
    let mut rig = Rig::new();
    let states = [
        OfferStatus::UserLinked {
            account_name: Some("zz_phone".to_owned()),
        },
        OfferStatus::Validated,
    ];
    start_add(&mut rig, &states);
    assert!(rig.shows("FAKE12"));
    assert!(rig.shows("Expires in"));
    rig.advance(POLL_EVERY - Duration::from_secs(1));
    assert_eq!(rig.count("poll_offer"), 0);
    rig.advance(Duration::from_secs(1));
    assert_eq!(rig.count("poll_offer"), 1);
    assert!(rig.shows("Approve it on your other device"));
    rig.advance(POLL_EVERY);
    rig.wait(|app| {
        matches!(&app.dialog, Some(Dialog::AddAccount(d)) if matches!(d.step, AddStep::Done(_)))
    });
    assert_eq!(rig.app().accounts.len(), 5);
    let saved = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.accounts.len(), 5);
    assert_eq!(rig.count("cancel_offer"), 0);
}

#[test]
fn an_expired_or_cancelled_offer_can_be_replaced() {
    for (state, expired) in [
        (OfferStatus::Expired, true),
        (OfferStatus::Cancelled, false),
    ] {
        let mut rig = Rig::new();
        start_add(&mut rig, &[state]);
        rig.advance(POLL_EVERY);
        match rig.step_of_add() {
            AddStep::Expired => assert!(expired),
            AddStep::Cancelled => assert!(!expired),
            _ => panic!("the offer did not end"),
        }
        rig.click("Get a new code");
        rig.wait(waiting_for_code);
        assert_eq!(rig.count("create_offer"), 2);
        assert_eq!(rig.count("redeem_offer"), 0);
    }
}

#[test]
fn closing_the_dialog_cancels_the_offer() {
    let mut rig = Rig::new();
    start_add(&mut rig, &[]);
    rig.click("Cancel");
    for _ in 0..3 {
        rig.turn();
    }
    assert_eq!(rig.count("cancel_offer"), 1);
    rig.advance(POLL_EVERY * 3);
    assert_eq!(rig.count("poll_offer"), 0);
}

// ------------------------------------------------------------ list logic

fn accounts() -> Vec<Account> {
    sample().into_iter().map(|r| r.account).collect()
}

fn names(accounts: &[Account], rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            Row::Group { name, count, .. } => format!("[{name} {count}]"),
            Row::Account(at) => accounts[*at].username.clone(),
        })
        .collect()
}

#[test]
fn groups_collapse_and_search_looks_inside_them() {
    let accounts = accounts();
    let open = HashSet::new();
    let shown = rows(&accounts, "", &open, true, ViewSort::Manual);
    assert_eq!(
        names(&accounts, &shown),
        [
            "[Main 2]",
            "zz_bravo",
            "zz_charlie",
            "[Trading 1]",
            "zz_alpha",
            "[Default 1]",
            "zz_delta"
        ]
    );
    let closed = HashSet::from(["1 Main".to_owned()]);
    let shown = rows(&accounts, "", &closed, true, ViewSort::Manual);
    assert_eq!(names(&accounts, &shown)[..2], ["[Main 2]", "[Trading 1]"]);
    let found = rows(&accounts, " BRAVO ", &closed, true, ViewSort::Manual);
    assert_eq!(names(&accounts, &found), ["[Main 1]", "zz_bravo"]);
    let flat = rows(&accounts, "bank", &open, false, ViewSort::Manual);
    assert_eq!(names(&accounts, &flat), ["zz_alpha"]);
    assert!(rows(&accounts, "nobody", &open, true, ViewSort::Manual).is_empty());
}

#[test]
fn sorting_by_name_and_by_last_use() {
    let mut accounts = accounts();
    let order: Vec<&str> = alphabetical(&accounts)
        .iter()
        .map(|id| {
            accounts
                .iter()
                .find(|a| a.id == *id)
                .unwrap()
                .username
                .as_str()
        })
        .collect();
    // Aliases count, and case does not.
    assert_eq!(order, ["zz_alpha", "zz_charlie", "zz_bravo", "zz_delta"]);

    let now = OffsetDateTime::now_utc();
    accounts[2].last_used = Some(now);
    accounts[0].last_used = Some(now - time::Duration::days(30));
    let recent = rows(
        &accounts,
        "",
        &HashSet::new(),
        false,
        ViewSort::RecentlyUsed,
    );
    assert_eq!(names(&accounts, &recent)[..2], ["zz_charlie", "zz_alpha"]);

    assert_eq!(aged(&accounts[0], Some(20), now), Some(30));
    assert_eq!(aged(&accounts[2], Some(20), now), None);
    assert_eq!(aged(&accounts[0], None, now), None);
}

#[test]
fn ctrl_and_shift_selection() {
    let ids: Vec<AccountId> = (0..5).map(|_| AccountId::random()).collect();
    let mut selection = Selection::default();
    let chosen = |s: &Selection| {
        (0..5)
            .filter(|&i| s.contains(ids[i]))
            .collect::<Vec<usize>>()
    };
    selection.click(ids[1], false, false, &ids);
    selection.click(ids[3], false, true, &ids);
    assert_eq!(chosen(&selection), [1, 2, 3]);
    selection.click(ids[2], true, false, &ids);
    assert_eq!(chosen(&selection), [1, 3]);
    selection.click(ids[4], true, false, &ids);
    assert_eq!(chosen(&selection), [1, 3, 4]);
    // Shift spans from the last plain or Ctrl click.
    selection.click(ids[0], false, true, &ids);
    assert_eq!(chosen(&selection), [0, 1, 2, 3, 4]);
    selection.click(ids[2], false, false, &ids);
    selection.step(true, false, &ids);
    selection.step(true, true, &ids);
    assert_eq!(chosen(&selection), [3, 4]);
}

#[test]
fn dropping_reorders_and_regroups() {
    let accounts = accounts();
    let id = |at: usize| accounts[at].id;
    let beside = |at, after| DropTarget::Beside { id: id(at), after };

    let moved = drop_accounts(&accounts, &[id(3)], &beside(1, false), true).unwrap();
    assert_eq!(moved.order, [id(0), id(3), id(1), id(2)]);
    assert_eq!(moved.regroup, [(id(3), "1 Main".to_owned())]);

    let group = DropTarget::Group("1 Main".to_owned());
    let moved = drop_accounts(&accounts, &[id(3), id(0)], &group, true).unwrap();
    assert_eq!(moved.order, [id(1), id(2), id(0), id(3)]);
    assert_eq!(moved.regroup.len(), 2);

    // Without groups on screen, nothing changes group.
    let moved = drop_accounts(&accounts, &[id(3)], &beside(0, false), false).unwrap();
    assert!(moved.regroup.is_empty());
    assert_eq!(
        drop_accounts(&accounts, &[id(1)], &beside(2, false), true),
        None
    );
}

#[test]
fn a_drop_and_a_sort_are_saved() {
    let mut rig = Rig::new();
    let moving = [rig.id(3)];
    let target = DropTarget::Beside {
        id: rig.id(0),
        after: false,
    };
    rig.app().drop_on(&moving, &target);
    rig.settle();
    let saved = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.accounts[0].account.username, "zz_delta");
    assert_eq!(saved.accounts[0].account.group, "2 Trading");

    rig.app().sort_by_name();
    rig.settle();
    let saved = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.accounts[0].account.username, "zz_alpha");
}

#[test]
fn an_edit_enforces_limits_and_keeps_other_fields() {
    let account = accounts().remove(0);
    let mut draft = Draft::new(&account);
    draft.now.alias = "x".repeat(51);
    assert!(draft.edit().is_err());
    draft.now.alias = "New".to_owned();
    draft.now.group = "  ".to_owned();
    draft.now.fields = vec![("a".into(), "1".into()), (String::new(), String::new())];
    let mut changed = account.clone();
    changed.description = "set elsewhere".to_owned();
    draft.edit().unwrap().apply(&mut changed);
    assert_eq!(changed.alias, "New");
    assert_eq!(changed.group, "Default");
    assert_eq!(changed.fields.len(), 1);
    assert_eq!(changed.description, "set elsewhere");
    draft.now.fields.push(("a".into(), "2".into()));
    assert!(draft.edit().is_err());
}

#[test]
fn an_unsavable_edit_is_not_thrown_away() {
    let mut rig = Rig::new();
    let (first, second) = (rig.id(0), rig.id(1));
    rig.app().selection.set(first);
    rig.turn();
    let draft = rig.app().draft.as_mut().unwrap();
    draft.now.description = "typed".to_owned();
    draft.now.fields = vec![(String::new(), "value".to_owned())];
    rig.app().selection.set(second);
    rig.turn();
    assert_eq!(rig.app().draft.as_ref().unwrap().now.description, "typed");
    rig.app().start_exit();
    assert!(!rig.app().may_close && !rig.app().exiting);
    rig.turn();
    assert!(rig.shows("were not saved"));
}

#[test]
fn an_edit_is_saved_when_the_selection_moves() {
    let mut rig = Rig::new();
    let (first, second) = (rig.id(0), rig.id(1));
    rig.app().selection.set(first);
    rig.turn();
    rig.app().draft.as_mut().unwrap().now.alias = "Renamed".to_owned();
    rig.app().selection.set(second);
    rig.turn();
    rig.settle();
    let saved = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.accounts[0].account.alias, "Renamed");
}

// ---------------------------------------------------------- hide usernames

#[test]
fn hidden_usernames_never_reach_the_screen() {
    let mut rig = Rig::new();
    let id = rig.id(2);
    rig.app().selection.set(id);
    rig.turn();
    assert!(rig.painted().contains("zz_charlie"));

    rig.click("Hide usernames");
    rig.settle();
    let check = |rig: &Rig| {
        let painted = rig.painted();
        assert!(painted.contains("Account 3"), "{painted}");
        for hidden in ["zz_", "1003", "_display"] {
            assert!(!painted.contains(hidden), "{hidden} in {painted}");
        }
        assert!(!rig.shows("zz_"));
    };
    check(&rig);
    let dialogs: [fn(&mut App, AccountId); 3] = [
        |app, id| app.open_quick_login(id),
        |app, id| app.dialog = Some(Dialog::Remove(vec![id])),
        |app, id| app.dialog = Some(Dialog::SignOutOthers(id)),
    ];
    for open in dialogs {
        open(rig.app(), id);
        rig.turn();
        rig.turn();
        check(&rig);
    }
}

#[test]
fn hidden_names_keep_a_harmless_alias() {
    let accounts = accounts();
    assert_eq!(shown_name(&accounts[0], true, 1), "Bank");
    assert_eq!(shown_name(&accounts[1], true, 2), "Account 2");
    assert_eq!(shown_name(&accounts[2], true, 3), "Account 3");
    assert_eq!(shown_name(&accounts[1], false, 2), "zz_bravo");
}

// ------------------------------------------------------- saving and unlock

#[test]
fn a_failed_save_stays_visible_until_a_save_works() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.vault.broken.store(true, Ordering::SeqCst);
    rig.app().remove(vec![id]);
    rig.settle();
    assert!(rig.shows("Changes not saved"));
    rig.advance(Duration::from_secs(600));
    rig.app().open_settings(Tab::General);
    rig.turn();
    assert!(rig.shows("Changes not saved"));

    // Closing is refused while the file cannot be written.
    rig.app().start_exit();
    rig.settle();
    assert!(!rig.app().may_close);
    assert!(rig.shows("Close and lose the changes"));
    rig.click("Keep the app open");

    rig.vault.broken.store(false, Ordering::SeqCst);
    rig.click("Save again");
    rig.settle();
    assert!(!rig.shows("Changes not saved"));
    let saved = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    assert_eq!(saved.accounts.len(), 3);
    rig.app().start_exit();
    rig.wait(|app| app.may_close);
}

#[test]
fn a_wrong_password_is_explained_and_the_right_one_opens() {
    let vault = Arc::new(FlakyVault::default());
    let key = VaultKey::Password("FAKE-PASS".into());
    vault.save(&VaultData::default(), &key).unwrap();
    let mut rig = Rig::open(vault);
    rig.wait(|app| matches!(app.phase, Phase::Unlock(_)));
    for (typed, opens) in [("wrong", false), ("FAKE-PASS", true)] {
        if let Phase::Unlock(gate) = &mut rig.app().phase {
            gate.password.0 = typed.to_owned();
        }
        rig.turn();
        rig.click("Unlock");
        rig.settle();
        assert_eq!(matches!(rig.app().phase, Phase::Open), opens);
        assert_eq!(rig.shows("Check the password"), !opens);
    }
}

#[test]
fn first_run_needs_matching_passwords() {
    let mut rig = Rig::open(Arc::new(FlakyVault::default()));
    rig.wait(|app| matches!(app.phase, Phase::Create(_)));
    if let Phase::Create(gate) = &mut rig.app().phase {
        gate.use_password = true;
        gate.password.0 = "FAKE-ONE".to_owned();
        gate.confirm.0 = "FAKE-TWO".to_owned();
    }
    rig.turn();
    rig.click("Continue");
    assert!(rig.shows("The two passwords differ."));
    assert!(!rig.vault.exists());
    if let Phase::Create(gate) = &mut rig.app().phase {
        gate.confirm.0 = "FAKE-ONE".to_owned();
    }
    rig.turn();
    rig.click("Continue");
    rig.wait(|app| matches!(app.phase, Phase::Open));
    assert!(rig.vault.needs_password().unwrap());
    assert!(rig.shows("No accounts yet"));
}

#[test]
fn a_backup_with_the_wrong_password_is_not_restored() {
    let mut rig = Rig::new();
    let gate = &mut rig.app().new_key;
    gate.use_password = true;
    gate.password.0.push_str("FAKE-PASS");
    gate.confirm.0.push_str("FAKE-PASS");
    rig.app().change_password();
    rig.settle();
    for _ in 0..2 {
        let id = rig.id(0);
        rig.app().remove(vec![id]);
        rig.settle();
    }

    // The newest backup is now protected by the password.
    rig.app().open_settings(Tab::Backups);
    rig.wait(|app| app.backups.is_some());
    let newest = rig.app().backups.as_ref().unwrap()[0].clone();
    rig.app().ask_restore(newest);
    rig.app().restore();
    rig.settle();
    assert!(matches!(rig.app().dialog, Some(Dialog::Restore(_))));
    assert!(rig.app().unsaved.is_none());
    assert_eq!(rig.app().accounts.len(), 2);

    if let Some(Dialog::Restore(dialog)) = &mut rig.app().dialog {
        dialog.password.0 = "FAKE-PASS".to_owned();
    }
    rig.app().restore();
    rig.settle();
    assert!(rig.app().dialog.is_none());
    assert_eq!(rig.app().accounts.len(), 3);
}

// --------------------------------------------------------- import and risk

#[test]
fn import_previews_first_and_never_turns_on_risky_settings() {
    let mut rig = Rig::new();
    rig.app().open_import();
    if let Some(Dialog::Import(dialog)) = &mut rig.app().dialog {
        dialog.path = "C:\\fake\\AccountData.json".to_owned();
    }
    rig.app().preview_import();
    rig.settle();
    assert!(rig.shows("1 ready"));
    assert!(rig.shows("is not changed"));
    assert_eq!(rig.app().accounts.len(), 4);
    if let Some(Dialog::Import(dialog)) = &mut rig.app().dialog {
        dialog.with_settings = true;
    }
    rig.app().commit_import();
    rig.app().commit_import();
    rig.settle();
    assert!(matches!(&rig.app().dialog, Some(Dialog::Import(d))
        if matches!(d.step, ImportStep::Done(s) if s.added == 1)));
    let settings = rig.vault.open(&VaultKey::WindowsUser).unwrap().settings;
    assert!(!settings.launch.multi_instance);
    assert!(!settings.launch.multi_instance_risk_accepted);
    assert!(!settings.launch.hold_client_cookie_file);
    assert!(!settings.api.enabled);
    assert!(!settings.general.auto_refresh_cookies);
    assert!(!settings.general.auto_refresh_risk_accepted);
}

#[test]
fn multi_instance_needs_its_notice_first() {
    let mut rig = Rig::new();
    rig.app().open_settings(Tab::MultiInstance);
    rig.turn();
    let saved = |rig: &Rig| {
        rig.vault
            .open(&VaultKey::WindowsUser)
            .unwrap()
            .settings
            .launch
    };

    rig.click("Turn on: Allow several Roblox clients at once");
    assert!(matches!(
        rig.app().dialog,
        Some(Dialog::Risk(Risk::MultiInstance))
    ));
    assert!(rig.shows("but we don\u{2019}t ban for it"));
    assert!(rig.shows("We have not confirmed that the poster is Roblox staff."));
    rig.settle();
    assert!(!saved(&rig).multi_instance);

    rig.click("Keep it off");
    rig.settle();
    assert!(!saved(&rig).multi_instance);
    assert!(!saved(&rig).multi_instance_risk_accepted);

    rig.click("Turn on: Allow several Roblox clients at once");
    rig.click("I understand, turn it on");
    rig.settle();
    assert!(saved(&rig).multi_instance);
    assert!(saved(&rig).multi_instance_risk_accepted);
}

// ---------------------------------------------------------------- keyboard

fn press(rig: &mut Rig, modifiers: egui::Modifiers, key: egui::Key) {
    rig.harness.key_press_modifiers(modifiers, key);
    rig.harness.step();
    rig.harness.step();
}

fn focused(rig: &Rig, label: &str) -> bool {
    rig.harness
        .query_all_by_label(label)
        .any(|node| node.is_focused())
}

#[test]
fn the_list_is_worked_with_keys_alone() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new();
    let first = rig.app().visible()[0];
    rig.app().selection.set(first);
    rig.turn();

    // What Windows sends for Ctrl.
    press(&mut rig, Modifiers::CTRL | Modifiers::COMMAND, Key::A);
    assert_eq!(rig.app().selection.len(), 4);
    press(&mut rig, Modifiers::NONE, Key::Delete);
    assert!(matches!(&rig.app().dialog, Some(Dialog::Remove(ids)) if ids.len() == 4));
    press(&mut rig, Modifiers::NONE, Key::Escape);
    assert!(rig.app().dialog.is_none());

    press(&mut rig, Modifiers::NONE, Key::Escape);
    rig.app().selection.set(first);
    rig.turn();
    press(&mut rig, Modifiers::NONE, Key::F2);
    rig.turn();
    assert!(rig.harness.ctx.text_edit_focused());
}

#[test]
fn alt_and_an_arrow_move_the_selected_account() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new();
    let before = rig.app().visible();
    // The first two share a group.
    rig.app().selection.set(before[0]);
    rig.turn();
    press(&mut rig, Modifiers::ALT, Key::ArrowDown);
    rig.settle();
    assert_eq!(rig.app().visible()[..2], [before[1], before[0]]);
    press(&mut rig, Modifiers::ALT, Key::ArrowUp);
    rig.settle();
    assert_eq!(rig.app().visible(), before);
}

#[test]
fn shift_f10_opens_the_row_menu_with_the_keyboard_in_it() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new();
    let id = rig.app().visible()[0];
    rig.app().selection.set(id);
    rig.turn();
    press(&mut rig, Modifiers::SHIFT, Key::F10);
    rig.turn();
    assert!(focused(&rig, "Launch"), "{}", rig.painted());
    press(&mut rig, Modifiers::NONE, Key::Escape);
    assert!(!rig.app().row_menu);
}

#[test]
fn tab_goes_through_the_title_bar_from_left_to_right() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new();
    let order = [
        "Search everything",
        "Accounts",
        "Running",
        "Groups",
        "Games",
        "Schedules",
        "Settings",
        "Filter accounts",
        "Sort",
        "Show faces",
        "Hide usernames",
        "Add account",
    ];
    for name in order {
        press(&mut rig, Modifiers::NONE, Key::Tab);
        assert!(focused(&rig, name), "expected {name}");
    }
}

#[test]
fn tab_visits_scripts_when_a_host_folder_is_approved() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::with_host();
    let order = [
        "Search everything",
        "Accounts",
        "Running",
        "Groups",
        "Games",
        "Schedules",
        "Scripts",
        "Settings",
    ];
    for name in order {
        press(&mut rig, Modifiers::NONE, Key::Tab);
        assert!(focused(&rig, name), "expected {name}");
    }
}

#[test]
fn decline_has_the_keyboard_and_enter_never_approves() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new();
    rig.quick_login("");
    rig.type_code("FAKE12");
    rig.click("Look up code");
    rig.settle();
    rig.turn();
    assert!(matches!(rig.step_of_quick_login(), Step::Confirm(_)));
    assert!(focused(&rig, "Decline"));
    press(&mut rig, Modifiers::NONE, Key::Tab);
    assert!(focused(&rig, "Approve"));
    press(&mut rig, Modifiers::NONE, Key::Enter);
    rig.settle();
    assert!(matches!(rig.step_of_quick_login(), Step::Confirm(_)));
}
