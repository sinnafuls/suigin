//! "Join NAME's server".

use ram_core::account::{JobId, JoinTarget, PlaceId};
use ram_core::roblox::{Presence, PresenceKind};

use super::*;
use crate::tests::screens_games::rig as launching_rig;

fn job_id(n: u128) -> JobId {
    JobId(uuid::Uuid::from_u128(n))
}

fn put(rig: &mut Rig, at: usize, kind: PresenceKind, job: Option<u128>) {
    let user = rig.app().accounts[at].user_id;
    let presence = Presence {
        user,
        kind,
        place: job.map(|_| PlaceId(7001)),
        universe: None,
        job: job.map(job_id),
        last_location: None,
    };
    rig.app().presence.insert(user, presence);
}

#[test]
fn the_others_are_launched_into_the_server_of_the_one_picked() {
    let (mut rig, launcher) = launching_rig();
    rig.app().settings.general.show_presence = true;
    put(&mut rig, 0, PresenceKind::InGame, Some(1));
    let (host, other) = (rig.id(0), rig.id(1));
    rig.app().join_server(host, vec![host, other]);
    rig.wait(|_| !launcher.launched.lock().unwrap().is_empty());
    let launched = launcher.launched.lock().unwrap();
    assert_eq!(launched.len(), 1);
    let there = JoinTarget::Server {
        place: PlaceId(7001),
        job: job_id(1),
    };
    assert_eq!(launched[0].1, there);
}

#[test]
fn an_offline_or_hidden_server_is_explained_without_hidden_names() {
    let mut rig = Rig::new();
    rig.app().settings.general.show_presence = true;
    let id = rig.id(0);
    let why = |rig: &mut Rig| rig.app().server_of(id).unwrap_err();
    put(&mut rig, 0, PresenceKind::Offline, None);
    assert!(why(&mut rig).contains("offline"));
    put(&mut rig, 0, PresenceKind::InGame, None);
    assert!(why(&mut rig).contains("Roblox hides the server"));
    put(&mut rig, 0, PresenceKind::Online, None);
    assert!(why(&mut rig).contains("not in a game"));

    let username = rig.app().accounts[0].username.clone();
    rig.app().settings.general.hide_usernames = true;
    assert!(!why(&mut rig).contains(&username));
}

#[test]
fn the_account_menu_offers_it() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.app().selection.set(id);
    rig.app().row_menu = true;
    rig.turn();
    rig.turn();
    assert!(rig.shows("'s server"));
}
