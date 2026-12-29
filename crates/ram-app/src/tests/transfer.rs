//! The export and import dialog.

use super::*;
use crate::view::Transfer;

fn dialog(rig: &mut Rig) -> &mut Transfer {
    match &mut rig.app().dialog {
        Some(Dialog::Transfer(d)) => d,
        _ => panic!("no export dialog"),
    }
}

fn fill(rig: &mut Rig, password: &str, confirm: &str) {
    let d = dialog(rig);
    "fake.suigin-export".clone_into(&mut d.path);
    password.clone_into(&mut d.password.0);
    confirm.clone_into(&mut d.confirm.0);
    rig.turn();
}

#[test]
fn an_export_needs_the_password_twice_and_is_previewed_before_import() {
    let mut rig = Rig::new();
    rig.harness.set_size(egui::vec2(1100.0, 900.0));
    let id = rig.id(0);
    rig.app().selection.set(id);
    rig.app().open_export();
    rig.turn();
    fill(&mut rig, "FAKE-EXPORT", "another");
    rig.click("Export to file");
    assert!(rig.shows("The two passwords differ."));

    fill(&mut rig, "FAKE-EXPORT", "FAKE-EXPORT");
    rig.click("Export to file");
    rig.wait(|app| app.dialog.is_none());
    assert!(rig.shows("without sign-ins or passwords"));

    rig.app().open_export_import();
    rig.turn();
    fill(&mut rig, "wrong", "");
    rig.click("Show what is in it");
    rig.settle();
    assert!(rig.shows("The password is wrong, or the file is damaged."));

    fill(&mut rig, "FAKE-EXPORT", "");
    let saves = rig.vault.saves.load(Ordering::SeqCst);
    rig.click("Show what is in it");
    rig.settle();
    assert!(rig.shows("already in your list"));
    assert!(rig.shows("Add 0 accounts"));
    assert!(!rig.painted().contains("FAKE"));
    assert_eq!(rig.vault.saves.load(Ordering::SeqCst), saves);
}

#[test]
fn hidden_usernames_stay_hidden_in_the_preview() {
    let mut rig = Rig::new();
    let id = rig.id(1);
    let username = rig.app().accounts[1].username.clone();
    rig.app().selection.set(id);
    rig.app().open_export();
    rig.turn();
    fill(&mut rig, "p", "p");
    rig.click("Export to file");
    rig.wait(|app| app.dialog.is_none());
    rig.app().settings.general.hide_usernames = true;
    rig.app().open_export_import();
    fill(&mut rig, "p", "");
    rig.click("Show what is in it");
    rig.settle();
    assert!(!rig.painted().contains(&username));
}
