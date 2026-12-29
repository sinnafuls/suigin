//! Show window and Close client in the account menu.

use super::*;

/// The first two accounts run a client each, and all three are selected.
fn open() -> Rig {
    let mut rig = Rig::new(true);
    rig.launch(&[0, 1]);
    rig.scan(|app| app.instances.len() == 2);
    rig.press(Modifiers::CTRL, Key::A);
    menu(&mut rig);
    rig
}

fn menu(rig: &mut Rig) {
    rig.app().open_row_menu();
    rig.turn();
    rig.turn();
}

#[test]
fn close_client_closes_those_of_the_selection() {
    let mut rig = open();
    rig.click("Close client");
    rig.settle();
    rig.scan(|app| app.instances.is_empty());
    assert_eq!(rig.processes.closed.lock().unwrap().len(), 2);
}

#[test]
fn closing_several_with_a_protected_one_asks() {
    let mut rig = Rig::new(true);
    rig.launch(&[0, 1]);
    rig.scan(|app| app.instances.len() == 2);
    let ids = [rig.id(0), rig.id(1)];
    rig.app().set_protected(vec![ids[0]], true);
    rig.settle();
    rig.wait(|app| app.accounts[0].protected);
    rig.app().selection.all(&ids);
    menu(&mut rig);
    rig.click("Close client");
    assert!(rig.shows("Close the clients of 2 accounts?"));
    assert!(rig.processes.closed.lock().unwrap().is_empty());
    rig.click_last("Close");
    rig.settle();
    assert_eq!(rig.processes.closed.lock().unwrap().len(), 2);
}

#[test]
fn closing_one_protected_client_does_not_ask() {
    let mut rig = Rig::new(true);
    rig.launch(&[0]);
    rig.scan(|app| app.instances.len() == 1);
    let id = rig.id(0);
    rig.app().set_protected(vec![id], true);
    rig.settle();
    rig.app().selection.set(id);
    menu(&mut rig);
    rig.click("Close client");
    rig.settle();
    assert_eq!(rig.processes.closed.lock().unwrap().len(), 1);
}

#[test]
fn show_window_asks_the_engine() {
    let mut rig = open();
    // Gone without the app knowing, so the call has something to say.
    rig.processes.running.lock().unwrap().clear();
    rig.click("Show window");
    rig.settle();
    rig.wait(|app| !app.notices.is_empty());
}

#[test]
fn there_is_nothing_to_show_without_a_client() {
    let mut rig = Rig::new(true);
    rig.press(Modifiers::CTRL, Key::A);
    menu(&mut rig);
    assert!(rig.shows("Mark as done"));
    assert!(!rig.shows("Show window"));
    assert!(!rig.shows("Close client"));
}
