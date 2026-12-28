//! The Groups page and the pool controls of a session.

use ram_core::groups::{Grouping, JoinMode, PoolServer, ServerPool};

use super::*;
use crate::dialog::Dialog;
use crate::view::{GroupDialog, GroupTab};

const LINK: &str = "https://www.roblox.com/games/77/x?privateServerLinkCode=FAKE-LINK-9";

fn saved(rig: &Rig) -> Grouping {
    rig.vault.open(&VaultKey::WindowsUser).unwrap().grouping
}

/// The control of that name, which comes after the words beside it.
fn pick(rig: &mut Rig, name: &str) {
    rig.harness.get_all_by_label(name).last().unwrap().click();
    rig.harness.step();
    rig.harness.step();
}

fn pool(rig: &mut Rig) -> ServerPool {
    let server = |name: &str, place| PoolServer {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        target: JoinTarget::Place {
            place: PlaceId(place),
        },
    };
    let pool = ServerPool {
        id: Uuid::new_v4(),
        name: "Farm".to_owned(),
        servers: vec![server("First", 10), server("Second", 20)],
    };
    rig.runtime
        .block_on(rig.engine.save_pool(pool.clone()))
        .unwrap();
    rig.wait(|app| !app.groups.data.pools.is_empty());
    pool
}

#[test]
fn looking_at_a_group_saves_nothing_and_its_choices_are_saved_at_once() {
    let mut rig = Rig::new(true);
    pool(&mut rig);
    rig.app().open_page(Page::Groups);
    rig.settle();
    assert!(saved(&rig).configs.is_empty());

    pick(&mut rig, "Server joining");
    rig.click("Round-robin");
    pick(&mut rig, "Server pool");
    rig.click("Farm");
    pick(&mut rig, "Replace finished accounts");
    rig.settle();
    let config = saved(&rig).configs[0].clone();
    assert_eq!(config.mode, JoinMode::RoundRobin);
    assert!(config.pool.is_some() && config.rotation.enabled);

    rig.click("Launch group");
    rig.scan(|app| app.instances.len() == 3);
    let started = *rig.launcher.started.lock().unwrap();
    assert_eq!(started, 3);
}

#[test]
fn a_private_server_is_added_masked_and_a_pool_goes_only_after_asking() {
    let mut rig = Rig::new(true);
    rig.app().open_page(Page::Groups);
    rig.app().groups.tab = GroupTab::Pools;
    rig.turn();
    rig.click("New pool");
    let Some(Dialog::Groups(GroupDialog::Pool { name, .. })) = &mut rig.app().dialog else {
        panic!("no dialog");
    };
    "Farm".clone_into(name);
    rig.turn();
    rig.click("Save");
    rig.settle();

    rig.click("Add server to Farm");
    let Some(Dialog::Groups(GroupDialog::Server(form))) = &mut rig.app().dialog else {
        panic!("no dialog");
    };
    "Private one".clone_into(&mut form.name);
    LINK.clone_into(&mut form.link.0);
    rig.turn();
    let shown = |rig: &Rig| {
        rig.harness
            .query_all_by(|node| node.value().is_some_and(|v| v.contains("FAKE")))
            .next()
            .is_some()
    };
    assert!(!shown(&rig));
    rig.click("Save");
    rig.settle();
    let server = saved(&rig).pools[0].servers[0].clone();
    assert!(matches!(
        server.target,
        JoinTarget::PrivateServer {
            place: PlaceId(77),
            ..
        }
    ));
    assert!(rig.shows("Private server, place 77"));
    assert!(!rig.shows("FAKE") && !shown(&rig));

    rig.click("Delete pool Farm");
    rig.press(Modifiers::NONE, Key::Escape);
    rig.settle();
    assert_eq!(saved(&rig).pools.len(), 1);
    rig.click("Delete pool Farm");
    rig.harness
        .query_all_by_label("Delete")
        .last()
        .unwrap()
        .click();
    rig.harness.step();
    rig.settle();
    assert!(saved(&rig).pools.is_empty());
}

#[test]
fn a_session_uses_the_pool_that_is_chosen_for_it() {
    let mut rig = Rig::new(true);
    pool(&mut rig);
    let id = rig.save_session("Evening", &[0, 1], None);
    rig.app().open_page(Page::Sessions);
    rig.turn();
    rig.app().select_session(id);
    rig.settle();
    pick(&mut rig, "Server pool");
    rig.click("Farm");
    pick(&mut rig, "Server joining");
    rig.click("Round-robin");
    rig.settle();
    let session = rig.saved_sessions()[0].clone();
    assert_eq!(session.mode, JoinMode::RoundRobin);
    assert!(session.pool.is_some());
    assert!(rig.shows("Second"));

    rig.click("Start session");
    rig.scan(|app| app.instances.len() == 2);
}
