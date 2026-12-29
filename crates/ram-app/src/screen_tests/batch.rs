//! Editing several accounts at once.

use ram_core::instance::ProcessPriority;
use ram_core::traits::Vault;

use super::*;
use crate::view::batch::Field;

fn open(rig: &mut Rig) {
    rig.press(Modifiers::CTRL, Key::A);
    rig.app().open_row_menu();
    rig.turn();
    rig.turn();
    rig.click("Edit selected\u{2026}");
}

fn form(rig: &mut Rig) -> &mut crate::view::batch::Form {
    let Some(Dialog::Batch(dialog)) = &mut rig.app().dialog else {
        panic!("the batch dialog is not open");
    };
    &mut dialog.form
}

#[test]
fn a_change_is_saved_once_for_all_of_them() {
    let mut rig = Rig::new(true);
    open(&mut rig);
    assert!(rig.shows("Edit 3 accounts"));
    form(&mut rig).priority = Some(ProcessPriority::Low);
    form(&mut rig).fps_cap = Field::Set("x".to_owned());
    // The new row moves the buttons.
    rig.turn();
    rig.turn();
    rig.click("Apply");
    assert!(rig.shows("The FPS cap must be a number."));
    form(&mut rig).fps_cap = Field::Set("45".to_owned());
    rig.turn();
    let saves = rig.vault.backups().unwrap().len();
    rig.click("Apply");
    rig.settle();
    rig.wait(|app| app.accounts.iter().all(|a| a.fps_cap == Some(45)));
    assert_eq!(rig.vault.backups().unwrap().len(), saves + 1);
    let data = rig.data();
    assert!(
        data.accounts
            .iter()
            .all(|r| r.account.priority == ProcessPriority::Low && r.cookie.is_some())
    );
}

#[test]
fn a_protected_one_is_asked_about() {
    let mut rig = Rig::new(true);
    let id = rig.id(0);
    rig.app().set_protected(vec![id], true);
    rig.settle();
    rig.wait(|app| app.accounts[0].protected);
    open(&mut rig);
    // Ctrl+A left the protected one out.
    assert!(rig.shows("Edit 2 accounts"));
    rig.press(Modifiers::NONE, Key::Escape);
    let visible = rig.app().visible();
    rig.app().selection.all(&visible);
    rig.app().open_batch_edit();
    form(&mut rig).mute = Some(Some(true));
    rig.turn();
    rig.click("Apply");
    assert!(rig.shows("One of them is protected. Change it too?"));
    assert_eq!(rig.data().accounts[0].account.client.mute, None);
    rig.click("Apply anyway");
    rig.settle();
    rig.wait(|app| app.accounts.iter().all(|a| a.client.mute == Some(true)));
}

#[test]
fn an_account_that_is_gone_is_reported() {
    let mut rig = Rig::new(true);
    open(&mut rig);
    let gone = rig.id(2);
    let engine = Arc::clone(&rig.app().engine);
    rig.runtime
        .block_on(engine.remove_accounts(&[gone]))
        .unwrap();
    form(&mut rig).mute = Some(Some(true));
    rig.turn();
    rig.click("Apply");
    rig.settle();
    rig.wait(|app| {
        app.notices
            .iter()
            .any(|n| n.text.message == "One account was skipped: it is no longer here.")
    });
    assert_eq!(rig.data().accounts.len(), 2);
}
