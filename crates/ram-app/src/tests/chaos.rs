//! A tiny window, a pile of notices, and accounts that vanish under a dialog.

use super::*;
use crate::clipboard::SecretKind;
use crate::view::Page;

const PAGES: [Page; 5] = [
    Page::Accounts,
    Page::Running,
    Page::Sessions,
    Page::Games,
    Page::Settings,
];

fn open_dialog(rig: &mut Rig, which: usize, id: AccountId) {
    let app = rig.app();
    match which {
        0 => app.dialog = Some(Dialog::Remove(vec![id])),
        1 => app.dialog = Some(Dialog::SignOutOthers(id)),
        2 => app.dialog = Some(Dialog::Secret(id, SecretKind::Cookie)),
        3 => app.open_cookie(Some(id)),
        4 => app.open_quick_login(id),
        _ => app.open_tools(id),
    }
}

#[test]
fn a_dialog_whose_account_disappears_still_draws_and_closes() {
    for which in 0..6 {
        let mut rig = Rig::new();
        let id = rig.id(0);
        rig.app().selection.set(id);
        rig.turn();
        open_dialog(&mut rig, which, id);
        rig.turn();

        let engine = Arc::clone(&rig.app().engine);
        rig.runtime.block_on(engine.remove_accounts(&[id])).unwrap();
        rig.app().refetch();
        rig.turn();
        rig.settle();
        rig.harness.key_press(egui::Key::Enter);
        rig.turn();
        rig.settle();
        rig.harness.key_press(egui::Key::Escape);
        rig.turn();
        rig.settle();

        assert!(rig.app().account(id).is_none(), "dialog {which}");
        assert_eq!(rig.app().accounts.len(), 3, "dialog {which}");
    }
}

#[test]
fn every_page_and_dialog_draws_in_a_tiny_window() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    // The app's minimum window, and well under it.
    for size in [egui::vec2(820.0, 480.0), egui::vec2(200.0, 150.0)] {
        rig.harness.set_size(size);
        for page in PAGES {
            rig.app().open_page(page);
            rig.turn();
        }
        rig.app().open_page(Page::Accounts);
        for which in 0..6 {
            rig.app().selection.set(id);
            open_dialog(&mut rig, which, id);
            rig.turn();
            rig.app().dialog = None;
            rig.turn();
        }
    }
    assert_eq!(rig.app().accounts.len(), 4);
}

#[test]
fn a_flood_of_long_notices_stays_bounded() {
    let mut rig = Rig::new();
    let long = "word ".repeat(2_000);
    for number in 0..500 {
        rig.app().info(format!("{number} {long}"));
    }
    rig.turn();

    assert_eq!(rig.app().notices.len(), 8);
    assert!(rig.app().notices[7].text.message.starts_with("499 "));
}
