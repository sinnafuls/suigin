//! "Add anyway" for a cookie Roblox refuses.

use ram_core::roblox::User;
use ram_core::{ApiError, StateKind};

use super::*;

const COOKIE: &str = "_|WARNING:-FAKE-COOKIE-9";

fn known(rig: &Rig, id: u64, name: &str) {
    let user = User {
        id: UserId(id),
        name: name.to_owned(),
        display_name: name.to_owned(),
    };
    let mut users = rig.api.users.lock().unwrap();
    users.insert("FAKE-OTHER".to_owned(), user);
}

fn paste(rig: &mut Rig) {
    rig.app().open_cookie(None);
    let Some(Dialog::Cookie(dialog)) = &mut rig.app().dialog else {
        panic!("no cookie dialog");
    };
    COOKIE.clone_into(&mut dialog.cookie.0);
    rig.app().submit_cookie();
    rig.settle();
}

fn type_name(rig: &mut Rig, name: &str) {
    let Some(Dialog::Cookie(dialog)) = &mut rig.app().dialog else {
        panic!("no cookie dialog");
    };
    name.clone_into(&mut dialog.anyway.name);
    rig.turn();
}

#[test]
fn a_refused_cookie_is_added_only_after_the_press() {
    let mut rig = Rig::new();
    rig.harness.set_size(egui::vec2(1100.0, 900.0));
    known(&rig, 2000, "zz_echo");
    rig.api.fail_next(ApiError::Moderated);
    paste(&mut rig);
    rig.click("Add anyway\u{2026}");
    type_name(&mut rig, "zz_echo");
    rig.click("Look up");
    rig.settle();
    assert!(rig.painted().contains("zz_echo"));
    assert!(rig.shows("Roblox did not say."));
    assert!(!rig.painted().contains("FAKE"));
    assert_eq!(rig.app().accounts.len(), 4);

    rig.click("Add anyway");
    rig.wait(|app| app.accounts.len() == 5);
    let added = &rig.app().accounts[4];
    assert_eq!(added.username, "zz_echo");
    assert_eq!(added.state.kind, StateKind::Moderated);
    assert!(rig.app().dialog.is_none());
}

#[test]
fn closing_the_dialog_stores_nothing() {
    let mut rig = Rig::new();
    let saves = rig.vault.saves.load(Ordering::SeqCst);
    rig.api.fail_next(ApiError::SessionExpired);
    paste(&mut rig);
    assert!(rig.shows("Add anyway\u{2026}"));
    rig.app().dialog = None;
    rig.settle();
    assert_eq!(rig.vault.saves.load(Ordering::SeqCst), saves);
}

#[test]
fn a_network_failure_offers_nothing() {
    let mut rig = Rig::new();
    rig.api.fail_next(ApiError::NotFound);
    paste(&mut rig);
    assert!(!rig.shows("Add anyway"));
}
