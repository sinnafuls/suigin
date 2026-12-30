//! The Games page and the account tools.

use egui::accesskit::Role;
use egui::{Key, Modifiers};
use ram_core::account::{JobId, JoinTarget};
use ram_core::mock::{MockGuard, MockLauncher, MockProcesses};
use ram_core::roblox::{Game, GameServer};
use ram_core::{PlaceId, UniverseId};
use ram_engine::ClientParts;

use super::*;
use crate::view::{GameTab, Page};

mod private_server;
mod regions;
mod retry_after;

fn server(n: u32, playing: u32) -> GameServer {
    GameServer {
        job: JobId(uuid::Uuid::from_u128(u128::from(n) << 96)),
        playing,
        max_players: 10,
        ping_ms: Some(40),
        fps: None,
        player_tokens: Vec::new(),
    }
}

fn game(place: u64, name: &str) -> Game {
    Game {
        place: PlaceId(place),
        universe: Some(UniverseId(1)),
        name: name.to_owned(),
        creator: Some("Fake Studio".to_owned()),
        playing: Some(1200),
    }
}

/// The usual rig with an engine that can start (fake) clients.
pub(super) fn rig() -> (Rig, Arc<MockLauncher>) {
    let mut rig = Rig::new();
    let launcher = Arc::new(MockLauncher::default());
    let engine = {
        let _inside = rig.runtime.enter();
        let parts = ClientParts {
            launcher: launcher.clone(),
            guard: Arc::new(MockGuard::default()),
            processes: Arc::new(MockProcesses::default()),
            log_folder: std::env::temp_dir().join("suigin-test-no-logs"),
        };
        let store = Store::new(rig.vault.clone());
        Engine::with_clients(store, rig.api.clone(), Arc::new(FakeImporter), parts)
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
    let app = App::new(engine, rig.runtime.handle().clone(), platform);
    *rig.app() = app;
    rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
    *rig.api.games.lock().unwrap() = vec![game(7001, "Fake Harbour"), game(7002, "Fake Tycoon")];
    *rig.api.servers.lock().unwrap() = vec![server(1, 10), server(2, 7), server(3, 2)];
    (rig, launcher)
}

fn open_game(rig: &mut Rig, tab: GameTab) {
    rig.app().open_page(Page::Games);
    rig.app().show_game(PlaceId(7001), tab);
    rig.turn();
    rig.settle();
}

fn choose(rig: &mut Rig, at: usize) {
    let id = rig.id(at);
    rig.app().selection.set(id);
}

/// The dialog's button, which is drawn after a page button of the same name.
fn click_in_dialog(rig: &mut Rig, label: &str) {
    rig.harness
        .query_all_by_label(label)
        .last()
        .expect("a button")
        .click();
    rig.harness.step();
    rig.harness.step();
}

#[test]
fn a_search_waits_for_a_pause_in_typing() {
    let (mut rig, _) = rig();
    press(&mut rig, Modifiers::CTRL, Key::Num4);
    assert_eq!(rig.app().page, Page::Games);
    let field = |rig: &Rig| {
        rig.harness
            .get_by_role_and_label(Role::TextInput, "Search games")
            .focus();
    };
    field(&rig);
    rig.harness.step();
    rig.harness
        .get_by_role_and_label(Role::TextInput, "Search games")
        .type_text("tyco");
    rig.harness.step();
    assert_eq!(rig.count("search"), 0);
    rig.wait(|app| app.games.has_results());
    rig.settle();
    assert_eq!(rig.count("search"), 1);
    assert!(rig.shows("Fake Tycoon"));
}

#[test]
fn two_quick_favourite_edits_both_stay() {
    let (mut rig, _) = rig();
    let place = |n| JoinTarget::Place { place: PlaceId(n) };
    rig.app().add_favourite("First".to_owned(), place(1));
    rig.app().add_favourite("Second".to_owned(), place(2));
    rig.settle();
    let names: Vec<String> = rig
        .app()
        .favourites
        .iter()
        .map(|f| f.name.clone())
        .collect();
    assert_eq!(names, ["First", "Second"]);
}

#[test]
fn a_rate_limit_shows_the_wait_and_holds_back_requests() {
    let (mut rig, _) = rig();
    rig.api.fail_next(ApiError::RateLimited {
        retry_after: Some(Duration::from_secs(90)),
    });
    rig.app().open_page(Page::Games);
    rig.app().games.query = "fake".to_owned();
    rig.app().search_games();
    rig.settle();
    assert!(rig.shows("Try again in"));
    rig.app().search_games();
    rig.settle();
    assert_eq!(rig.count("search"), 1);
}

#[test]
fn cancelling_the_player_finder_stops_the_call() {
    let (mut rig, _) = rig();
    open_game(&mut rig, GameTab::Find);
    rig.app().games.player = "zz_bravo".to_owned();
    rig.app().find_in_game();
    rig.harness.step();
    rig.click("Cancel");
    rig.settle();
    assert_eq!(rig.count("find_user"), 0);
    assert_eq!(rig.count("find_player"), 0);
    assert!(!rig.shows("was not found"));
}

#[test]
fn servers_of_a_game_that_was_left_are_dropped() {
    let (mut rig, _) = rig();
    rig.app().open_page(Page::Games);
    rig.app().show_game(PlaceId(7001), GameTab::Servers);
    // The request goes out, and no answer is taken before the game changes.
    rig.harness.step();
    rig.app().show_game(PlaceId(7002), GameTab::Places);
    rig.settle();
    assert_eq!(rig.count("servers"), 1);
    assert!(!rig.app().games.has_servers());
}

#[test]
fn joining_uses_the_chosen_accounts_and_points_to_multi_instance() {
    let (mut rig, launcher) = rig();
    choose(&mut rig, 0);
    open_game(&mut rig, GameTab::Servers);
    rig.click("Join fewest players");
    rig.wait(|_| !launcher.launched.lock().unwrap().is_empty());
    let joined = launcher.launched.lock().unwrap()[0].1.clone();
    let quietest = JoinTarget::Server {
        place: PlaceId(7001),
        job: server(3, 0).job,
    };
    assert_eq!(joined, quietest);

    let both = vec![rig.id(0), rig.id(1)];
    rig.app().games.join_as(both);
    rig.turn();
    assert!(rig.painted().contains("2 accounts"));
    rig.click("Join any server");
    rig.settle();
    assert!(rig.shows("Only one client can run at a time"));
    assert_eq!(launcher.launched.lock().unwrap().len(), 1);
}

#[test]
fn a_password_change_checks_the_fields_and_forgets_them() {
    let (mut rig, _) = rig();
    let id = rig.id(0);
    rig.app().open_tools(id);
    rig.settle();
    rig.click("Change password");
    let fill = |rig: &mut Rig, again: &str| {
        let Some(Dialog::Tool(dialog)) = &mut rig.app().dialog else {
            panic!("no dialog");
        };
        dialog.fill_password("FAKE-OLD", "FAKE-NEW", again);
        rig.turn();
    };
    fill(&mut rig, "FAKE-TYPO");
    click_in_dialog(&mut rig, "Change password");
    rig.settle();
    assert!(rig.shows("are not the same"));
    assert_eq!(rig.count("change_password"), 0);
    assert!(!rig.painted().contains("FAKE-"));

    fill(&mut rig, "FAKE-NEW");
    click_in_dialog(&mut rig, "Change password");
    rig.settle();
    assert_eq!(rig.count("change_password"), 1);
    assert!(rig.app().dialog.is_none());
    assert!(rig.shows("was changed"));
}

#[test]
fn a_security_check_sends_the_user_to_the_browser() {
    let (mut rig, _) = rig();
    let id = rig.id(0);
    rig.app().open_tools(id);
    rig.settle();
    rig.click("Sign out other sessions");
    rig.api
        .fail_next(ApiError::ChallengeRequired { kind: None });
    rig.click("Sign them out");
    rig.settle();
    assert!(rig.shows("Roblox wants a security check"));
    assert!(!rig.shows("were signed out"));
    rig.click("Open browser for the check");
    assert!(rig.shows("Browser windows are not available here"));
}

#[test]
fn a_friend_request_names_the_person_before_it_is_sent() {
    let (mut rig, _) = rig();
    let id = rig.id(0);
    rig.app().open_tools(id);
    rig.settle();
    rig.app().tools.as_mut().unwrap().set_friend("zz_bravo");
    rig.turn();
    rig.click("Send request");
    rig.settle();
    assert!(rig.shows("user ID 1002"));
    assert_eq!(rig.count("send_friend_request"), 0);
    click_in_dialog(&mut rig, "Send request");
    rig.settle();
    assert_eq!(rig.count("send_friend_request"), 1);
}

#[test]
fn account_tools_open_from_the_menu_and_escape_goes_back() {
    let (mut rig, _) = rig();
    choose(&mut rig, 0);
    rig.turn();
    press(&mut rig, Modifiers::SHIFT, Key::F10);
    rig.click("Account tools");
    rig.settle();
    assert!(rig.app().tools.is_some());
    assert!(rig.shows("Outfits"));
    press(&mut rig, Modifiers::NONE, Key::Escape);
    assert!(rig.app().tools.is_none());
    assert_eq!(rig.app().page, Page::Accounts);
}

#[test]
fn a_game_shows_its_icon() {
    let (mut rig, _) = rig();
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 8, 8);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[90; 8 * 8 * 3]).unwrap();
    writer.finish().unwrap();
    *rig.api.picture.lock().unwrap() = Some(bytes);
    // Textures need the window, as in the real app.
    let window = rig.harness.ctx.clone();
    rig.app().attach(&window);
    rig.app().editing.general.show_images = true;
    rig.app().commit_settings();
    rig.settle();
    open_game(&mut rig, GameTab::Servers);
    rig.wait(|app| app.game_icon(PlaceId(7001)).is_some());
}
