//! The accounts of a group, what each does in it, and the group as a whole.

use super::*;
use crate::services::shell::Action;
use crate::view::GroupTab;

fn place(place: u64) -> JoinTarget {
    JoinTarget::Place {
        place: PlaceId(place),
    }
}

#[test]
fn accounts_are_ticked_in_and_taken_out_without_being_removed() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[], None);
    rig.open_group("Farm");
    rig.click("Add accounts");
    rig.click("zz_one");
    rig.click("zz_three");
    rig.click("Add 2 selected");
    rig.settle();
    assert_eq!(rig.saved_members("Farm"), [rig.id(0), rig.id(2)]);

    rig.click("Remove zz_one from group");
    rig.settle();
    assert_eq!(rig.saved_members("Farm"), [rig.id(2)]);
    assert_eq!(rig.data().accounts.len(), 3);
}

#[test]
fn an_account_in_two_groups_is_listed_once_and_launched_by_both() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0], None);
    rig.save_group("Trade", &[0, 1], None);
    let id = rig.id(0);
    assert_eq!(rig.saved_members("Farm"), [id]);
    assert_eq!(rig.saved_members("Trade"), [id, rig.id(1)]);
    assert!(rig.saved_members("Default").contains(&id));
    // The list keeps it under one heading.
    assert_eq!(rig.app().visible().iter().filter(|&&a| a == id).count(), 1);

    rig.app().selection.set(id);
    rig.open_group("Farm");
    rig.app().open_page(Page::Accounts);
    rig.turn();
    assert!(rig.shows("Remove from group Trade"));
    rig.click("Remove from group Farm");
    rig.settle();
    assert!(rig.saved_members("Farm").is_empty());
    assert_eq!(rig.saved_members("Trade"), [id, rig.id(1)]);
}

#[test]
fn a_member_has_its_own_game_in_a_group_and_nowhere_else() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0], None);
    rig.save_group("Trade", &[0], None);
    let id = rig.id(0);
    rig.open_group("Farm");
    rig.click("Edit zz_one");
    rig.app().groups.form.as_mut().unwrap().game = "77".to_owned();
    rig.app().groups.form.as_mut().unwrap().target_changed = true;
    rig.settle();
    assert_eq!(rig.saved_group("Farm").places[&id], place(77));
    assert_eq!(rig.saved_group("Trade").places[&id], place(1234));

    // Emptied, it goes back to the account's saved game or the default place.
    rig.app().groups.form.as_mut().unwrap().game = String::new();
    rig.app().groups.form.as_mut().unwrap().target_changed = true;
    rig.settle();
    assert!(!rig.saved_group("Farm").places.contains_key(&id));
}

#[test]
fn a_group_hotkey_and_the_palette_launch_the_group() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0, 1], Some("Ctrl+Alt+1"));
    rig.app().run_action(Action::Launch("Farm".to_owned()));
    rig.settle();
    rig.scan(|app| app.running.len() == 2);

    rig.press(Modifiers::CTRL | Modifiers::COMMAND, Key::K);
    let Some(Dialog::Palette(palette)) = &mut rig.app().dialog else {
        panic!("no palette");
    };
    "launch group farm".clone_into(&mut palette.query);
    rig.turn();
    assert!(rig.shows("Launch group Farm"));
    let running: Vec<_> = rig.app().instances.values().map(|i| i.process).collect();
    for process in running {
        rig.runtime
            .block_on(rig.engine.close_client(process))
            .unwrap();
    }
    rig.scan(|app| app.running.len() == 0);
    rig.press(Modifiers::NONE, Key::Enter);
    rig.settle();
    rig.scan(|app| app.running.len() == 2);
}

#[test]
fn a_private_link_of_a_member_is_masked_and_survives_other_edits() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0], None);
    let id = rig.id(0);
    rig.open_group("Farm");
    rig.click("Edit zz_one");
    let form = rig.app().groups.form.as_mut().unwrap();
    form.game = String::new();
    form.server.0 = "https://www.roblox.com/games/77/x?privateServerLinkCode=FAKE-LINK-9".into();
    form.target_changed = true;
    rig.settle();
    let link = rig.saved_group("Farm").places[&id].clone();
    assert!(matches!(link, JoinTarget::PrivateServer { .. }));
    rig.turn();
    let shown = rig
        .harness
        .query_all_by(|node| node.value().is_some_and(|v| v.contains("FAKE")))
        .count();
    assert!(shown == 0 && !rig.shows("FAKE"));
    rig.click("Set a position");
    rig.settle();
    let config = rig.saved_group("Farm");
    assert_eq!(config.places[&id], link);
    assert!(config.windows.contains_key(&id));
}

#[test]
fn deleting_a_group_keeps_its_accounts_and_their_other_groups() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0, 1], None);
    rig.save_group("Trade", &[1], None);
    rig.open_group("Farm");
    rig.click("Delete");
    rig.click_last("Delete");
    rig.settle();
    let data = rig.data();
    assert_eq!(data.accounts.len(), 3);
    assert!(data.grouping.config("Farm").is_none());
    assert!(data.accounts.iter().all(|r| !r.account.is_in("Farm")));
    assert_eq!(rig.saved_members("Trade"), [rig.id(1)]);
}

#[test]
fn renaming_keeps_what_was_being_typed_and_a_refresh_does_not_undo_it() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0], None);
    let id = rig.id(0);
    rig.open_group("Farm");
    let typed = |rig: &mut Rig| {
        rig.harness
            .get_by_label("Default place")
            .value()
            .unwrap_or_default()
    };
    rig.harness.get_by_label("Default place").focus();
    rig.turn();
    rig.harness.get_by_label("Default place").type_text("55");
    rig.turn();
    rig.app().refetch();
    rig.settle();
    assert_eq!(typed(&mut rig), "55");
    assert_eq!(rig.saved_group("Farm").default_place, None);

    rig.click("Edit zz_one");
    rig.app().groups.form.as_mut().unwrap().game = "77".to_owned();
    rig.app().groups.form.as_mut().unwrap().target_changed = true;
    rig.click("Rename");
    rig.name_dialog("Harvest");
    let config = rig.saved_group("Harvest");
    assert_eq!(config.default_place, Some(PlaceId(55)));
    assert_eq!(config.places[&id], place(77));
    assert!(rig.data().grouping.config("Farm").is_none());
    assert_eq!(rig.saved_members("Harvest"), [id]);
}

#[test]
fn a_group_is_made_of_the_running_clients() {
    let mut rig = Rig::new(true);
    rig.launch(&[0, 1]);
    rig.scan(|app| app.running.len() == 2);
    rig.open_group("Default");
    rig.click("From running clients");
    rig.settle();
    let made = rig.app().groups.group.clone().unwrap();
    assert_ne!(made, "Default");
    assert_eq!(rig.saved_members(&made), [rig.id(0), rig.id(1)]);
    assert_eq!(rig.saved_group(&made).places[&rig.id(0)], place(1234));
}

#[test]
fn a_group_made_from_the_pools_tab_is_shown() {
    let mut rig = Rig::new(true);
    rig.open_group("Default");
    rig.app().groups.tab = GroupTab::Pools;
    rig.turn();
    rig.click("New group");
    rig.name_dialog("Farm");
    assert!(rig.app().groups.tab == GroupTab::Groups);
    assert_eq!(rig.app().groups.group.as_deref(), Some("Farm"));
}

#[test]
fn launching_a_group_again_while_it_waits_says_so() {
    let mut rig = Rig::new(true);
    rig.save_group("Farm", &[0, 1], None);
    rig.engine.set_queue_paused(true).unwrap();
    rig.open_group("Farm");
    rig.click("Launch group");
    rig.settle();
    rig.wait(|app| app.running.stage_of(app.accounts[1].id).is_some());
    rig.click("Launch group");
    rig.settle();
    rig.wait(|app| app.notices.len() == 2);
    assert!(rig.shows("already waiting to launch"));
}
