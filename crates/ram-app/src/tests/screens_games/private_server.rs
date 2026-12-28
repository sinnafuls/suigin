//! Creating a free private server, and who may renew a join code.

use ram_core::account::PrivateCode;
use ram_core::error::NetworkFailure;
use ram_core::roblox::{PrivateServer, User};
use ram_core::secret::RedactedBody;
use ram_core::{ApiError, UserId};

use super::*;

fn open_dialog() -> Rig {
    let (mut rig, _) = rig();
    choose(&mut rig, 0);
    open_game(&mut rig, GameTab::Private);
    rig.click("Create free server");
    rig.turn();
    rig
}

fn create(rig: &mut Rig) {
    click_in_dialog(rig, "Create");
    rig.settle();
}

#[test]
fn it_asks_every_time_and_says_it_is_free() {
    let mut rig = open_dialog();
    assert!(rig.shows("Price: Free (0 Robux)"));
    assert!(rig.shows("Game: Fake Harbour"));
    assert_eq!(rig.count("create_private_server"), 0);
    create(&mut rig);
    assert_eq!(rig.count("create_private_server"), 1);
    rig.click("Create free server");
    rig.turn();
    assert!(rig.shows("Price: Free (0 Robux)"));
    assert_eq!(rig.count("create_private_server"), 1);
}

#[test]
fn an_unknown_outcome_is_not_sent_again_and_points_to_the_list() {
    for error in [
        ApiError::Network(NetworkFailure::Timeout),
        ApiError::Unexpected {
            status: 502,
            body: RedactedBody::new("", &[]),
        },
    ] {
        let mut rig = open_dialog();
        rig.api.fail_next(error);
        create(&mut rig);
        rig.settle();
        assert_eq!(rig.count("create_private_server"), 1);
        assert!(rig.shows("It is not known whether"));
    }
}

#[test]
fn a_refused_free_server_offers_no_paid_one() {
    let mut rig = open_dialog();
    rig.api.fail_next(ApiError::Unexpected {
        status: 400,
        body: RedactedBody::new("", &[]),
    });
    create(&mut rig);
    assert!(rig.shows("refused to create a free private server"));
    assert!(rig.shows("Suigin only creates free ones"));
    assert_eq!(rig.count("create_private_server"), 1);
}

#[test]
fn only_the_owner_is_offered_a_new_join_code() {
    let (mut rig, _) = rig();
    choose(&mut rig, 0);
    let id = rig.id(0);
    let own = rig.app().account(id).unwrap().user_id;
    let server = |n, owner| PrivateServer {
        id: Some(n),
        name: format!("Room {n}"),
        owner: Some(User {
            id: owner,
            name: "someone".to_owned(),
            display_name: "Someone".to_owned(),
        }),
        access_code: PrivateCode("FAKE-ACCESS".to_owned()),
        playing: 0,
        max_players: 10,
    };
    *rig.api.private.lock().unwrap() = vec![server(1, own), server(2, UserId(999_999))];
    open_game(&mut rig, GameTab::Private);
    assert!(rig.shows("Room 2"));
    assert_eq!(
        rig.harness
            .query_all_by_label("Renew the join code of Room 1")
            .count(),
        1
    );
    assert_eq!(
        rig.harness
            .query_all_by_label("Renew the join code of Room 2")
            .count(),
        0
    );
}

#[test]
fn a_game_of_an_unknown_universe_offers_no_new_server() {
    let (mut rig, _) = rig();
    choose(&mut rig, 0);
    rig.app().open_page(Page::Games);
    // Not among the games Roblox knows, so no universe is learnt.
    rig.app().show_game(PlaceId(9999), GameTab::Private);
    rig.turn();
    rig.settle();
    assert_eq!(
        rig.harness.query_all_by_label("Create free server").count(),
        0
    );
}
