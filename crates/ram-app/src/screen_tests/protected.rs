//! Protected accounts: the badge and menu, and what asks first.

use std::collections::HashSet;

use ram_core::StateKind;

use super::*;

fn protect(rig: &mut Rig, at: usize) {
    let id = rig.id(at);
    rig.app().set_protected(vec![id], true);
    rig.settle();
    rig.wait(|app| app.accounts[at].protected);
}

fn select(rig: &mut Rig, ats: &[usize]) {
    let ids: HashSet<AccountId> = ats.iter().map(|&at| rig.id(at)).collect();
    let mut visible: Vec<AccountId> = rig.app().visible();
    visible.retain(|id| ids.contains(id));
    rig.app().selection.all(&visible);
    rig.turn();
}

fn menu(rig: &mut Rig) {
    rig.app().open_row_menu();
    rig.turn();
    rig.turn();
}

/// The yes button of the open question.
fn confirm(rig: &mut Rig, button: &str) {
    rig.click_last(button);
    rig.settle();
}

#[test]
fn select_all_skips_a_protected_account_and_the_row_says_so() {
    let mut rig = Rig::new(true);
    protect(&mut rig, 1);
    assert!(rig.shows("zz_two is protected"));
    rig.press(Modifiers::CTRL, Key::A);
    assert_eq!(rig.app().selected(), [rig.id(0), rig.id(2)]);
}

#[test]
fn the_menu_protects_and_stops_protecting() {
    let mut rig = Rig::new(true);
    select(&mut rig, &[0, 1]);
    menu(&mut rig);
    rig.click("Protect");
    rig.settle();
    rig.wait(|app| app.accounts[0].protected && app.accounts[1].protected);
    assert!(rig.data().accounts[0].account.protected);
    menu(&mut rig);
    rig.click("Stop protecting");
    rig.settle();
    rig.wait(|app| app.accounts.iter().all(|a| !a.protected));
}

#[test]
fn launching_a_selection_with_one_asks_first() {
    let mut rig = Rig::new(true);
    protect(&mut rig, 1);
    select(&mut rig, &[0, 1]);
    rig.app().launch_selected();
    rig.turn();
    rig.turn();
    assert!(rig.shows("Launch 2 accounts?"));
    assert!(rig.shows("One of them is protected."));
    rig.press(Modifiers::NONE, Key::Escape);
    rig.settle();
    assert_eq!(*rig.launcher.started.lock().unwrap(), 0);

    rig.app().launch_selected();
    rig.turn();
    rig.turn();
    confirm(&mut rig, "Launch");
    rig.scan(|app| app.running.len() == 2);
    assert_eq!(*rig.launcher.started.lock().unwrap(), 2);
}

#[test]
fn marking_done_asks_and_removing_says_so() {
    let mut rig = Rig::new(true);
    protect(&mut rig, 0);
    select(&mut rig, &[0]);
    menu(&mut rig);
    rig.click("Mark as done");
    assert!(rig.shows("Mark as done: zz_one?"));
    assert!(rig.shows(
        "This account is protected. A protected account's client stays open and is not replaced."
    ));
    assert_eq!(rig.data().accounts[0].account.state.kind, StateKind::Ok);
    confirm(&mut rig, "Mark as done");
    rig.wait(|app| app.accounts[0].state.kind == StateKind::Done);

    rig.app().ask_remove();
    rig.turn();
    assert!(rig.shows("This account is protected."));
    assert_eq!(rig.data().accounts.len(), 3);
}

#[test]
fn close_all_leaves_a_protected_client_open() {
    let mut rig = Rig::new(true);
    rig.launch(&[0, 1]);
    protect(&mut rig, 0);
    rig.app().open_page(Page::Running);
    rig.scan(|app| app.running.len() == 2);
    rig.click("Close all");
    assert!(rig.shows("Close the running client?"));
    assert!(rig.shows("One protected client stays open."));
    rig.click_last("Close all");
    rig.settle();
    rig.scan(|app| app.running.len() == 1);
    assert_eq!(rig.processes.closed.lock().unwrap().len(), 1);
}
