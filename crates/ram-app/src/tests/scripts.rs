//! The Scripts page: the library, the editor, the accounts of a script, and the
//! notice before anything is written for them.

use ram_core::scripts::AccountScript;
use uuid::Uuid;

use super::*;
use crate::view::Page;

const TURN_ON: &str = "Turn on: Run scripts in your accounts' clients";

fn open(rig: &mut Rig) {
    rig.app().open_page(Page::Scripts);
    rig.turn();
}

fn new_script(rig: &mut Rig) -> Uuid {
    rig.click("New script");
    rig.wait(|app| app.script_view.selected.is_some());
    rig.settle();
    rig.app().script_view.selected.unwrap()
}

fn saved(rig: &mut Rig) -> Vec<AccountScript> {
    rig.app().engine.script_library().unwrap()
}

#[test]
fn scripts_come_before_the_notice_is_accepted() {
    let mut rig = Rig::with_host();
    // Tall enough to reach the row at the foot of the page.
    rig.harness.set_size(egui::vec2(1180.0, 2000.0));
    rig.app().open_settings(Tab::Scripts);
    rig.turn();
    rig.turn();
    rig.click(TURN_ON);
    assert!(matches!(
        rig.app().dialog,
        Some(Dialog::Risk(Risk::AccountScripts))
    ));
    assert!(!rig.app().settings.scripts.per_account);
    rig.click("Keep it off");
    rig.turn();
    assert!(!rig.app().settings.scripts.per_account_on());
    rig.click(TURN_ON);
    rig.click("I understand, turn it on");
    rig.wait(|app| app.settings.scripts.per_account_on());
    assert!(
        !rig.app().settings.scripts.heartbeat,
        "only that one turned on"
    );
}

#[test]
fn the_page_is_in_the_sidebar_and_opens_empty() {
    let mut rig = Rig::with_host();
    open(&mut rig);
    assert!(rig.shows("No script is open."));
}

#[test]
fn without_a_host_folder_the_page_is_not_offered_anywhere() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new();
    assert!(!rig.shows("Scripts"));
    // Opening it by name lands on Accounts instead.
    rig.app().open_page(Page::Scripts);
    rig.turn();
    assert_eq!(rig.app().page, Page::Accounts);
    // Ctrl+6 does nothing while it is hidden.
    press(&mut rig, Modifiers::CTRL, Key::Num6);
    rig.turn();
    assert_ne!(rig.app().page, Page::Scripts);
    // And the command palette does not list it.
    rig.app().open_palette();
    rig.turn();
    if let Some(Dialog::Palette(palette)) = &mut rig.app().dialog {
        "Scripts".clone_into(&mut palette.query);
    }
    rig.turn();
    rig.turn();
    assert!(
        !rig.painted().contains("Go to Scripts"),
        "{}",
        rig.painted()
    );
    // Settings says why the page is not there.
    rig.app().dialog = None;
    rig.harness.set_size(egui::vec2(1180.0, 2000.0));
    rig.app().open_settings(Tab::Scripts);
    rig.turn();
    rig.turn();
    assert!(
        rig.shows("Approve a host folder above first"),
        "{}",
        rig.painted()
    );
}

#[test]
fn with_a_host_folder_the_page_is_offered_and_leaving_it_returns_to_accounts() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::with_host();
    assert!(rig.shows("Scripts"));
    press(&mut rig, Modifiers::CTRL, Key::Num6);
    rig.turn();
    assert_eq!(rig.app().page, Page::Scripts);
    // Removing the last host closes the page.
    let root = rig.app().settings.scripts.hosts[0].root.clone();
    let engine = Arc::clone(&rig.app().engine);
    rig.runtime.block_on(engine.remove_host(&root)).unwrap();
    rig.app().refetch();
    rig.turn();
    assert_eq!(rig.app().page, Page::Accounts);
    assert!(!rig.shows("Scripts"));
}

#[test]
fn a_new_script_is_saved_and_edits_go_to_the_library() {
    let mut rig = Rig::with_host();
    open(&mut rig);
    let id = new_script(&mut rig);
    assert_eq!(saved(&mut rig).len(), 1);
    assert_eq!(saved(&mut rig)[0].id, id);
    assert_eq!(saved(&mut rig)[0].name, "Script 1");

    {
        let account = rig.id(0);
        let view = &mut rig.app().script_view;
        view.name = "Farm".to_owned();
        view.text = "print('farm')".to_owned();
        view.accounts.insert(account);
    }
    rig.app().save_current_script();
    rig.settle();
    rig.wait(|app| !app.script_view.dirty());
    let after = saved(&mut rig);
    assert_eq!(after[0].name, "Farm");
    assert_eq!(after[0].body, "print('farm')");
    assert_eq!(after[0].accounts, [rig.id(0)]);
}

#[test]
fn a_second_script_with_the_same_name_is_refused_and_shown() {
    let mut rig = Rig::with_host();
    open(&mut rig);
    let first = new_script(&mut rig);
    rig.app().save_current_script();
    rig.settle();
    rig.wait(|app| !app.script_view.dirty());
    let _ = first;
    // A second one, renamed to the first's name.
    let second = new_script(&mut rig);
    assert_ne!(saved(&mut rig).len(), 0);
    rig.app().script_view.name = "Script 1".to_owned();
    rig.app().script_view.text = "changed".to_owned();
    rig.app().save_current_script();
    rig.settle();
    let error = rig.app().script_view.error.clone();
    assert!(error.is_some(), "the taken name is refused");
    // The text is still in the fields, and the library was not changed.
    let kept = saved(&mut rig)
        .iter()
        .find(|s| s.id == second)
        .cloned()
        .unwrap();
    assert_eq!(
        kept.body,
        "-- Your script. It runs only in the client of the account you give it to.\n"
    );
}

#[test]
fn deleting_asks_first_and_takes_it_out() {
    let mut rig = Rig::with_host();
    open(&mut rig);
    new_script(&mut rig);
    rig.click("Delete script");
    rig.turn();
    assert!(rig.shows("Delete \u{201c}Script 1\u{201d}?"));
    rig.click("Cancel");
    rig.turn();
    assert_eq!(saved(&mut rig).len(), 1);
    rig.click("Delete script");
    rig.turn();
    rig.harness
        .query_all_by_label("Delete")
        .last()
        .unwrap()
        .click();
    rig.harness.step();
    rig.harness.step();
    rig.wait(|app| app.script_view.selected.is_none());
    rig.settle();
    assert!(saved(&mut rig).is_empty());
}

#[test]
fn unsaved_changes_ask_before_another_script_opens() {
    let mut rig = Rig::with_host();
    open(&mut rig);
    let first = new_script(&mut rig);
    rig.app().save_current_script();
    rig.settle();
    rig.wait(|app| !app.script_view.dirty());
    let second = new_script(&mut rig);
    assert_ne!(first, second);
    rig.app().save_current_script();
    rig.settle();
    rig.wait(|app| !app.script_view.dirty());
    rig.app().script_view.text.push_str("-- edited\n");
    rig.turn();
    rig.app().select_script(first);
    rig.turn();
    rig.turn();
    assert!(rig.shows("Discard the changes to this script?"));
    rig.click("Keep editing");
    rig.turn();
    assert_eq!(rig.app().script_view.selected, Some(second));
    assert!(rig.app().script_view.text.ends_with("-- edited\n"));
    rig.app().select_script(first);
    rig.turn();
    rig.turn();
    rig.click("Discard changes");
    rig.turn();
    rig.settle();
    assert_eq!(rig.app().script_view.selected, Some(first));
    assert!(!rig.app().script_view.text.contains("-- edited"));
}

#[test]
fn closing_asks_about_an_unsaved_script_and_can_save_it_then() {
    let mut rig = Rig::with_host();
    open(&mut rig);
    let id = new_script(&mut rig);
    rig.app().script_view.text = "print('last')".to_owned();
    rig.turn();
    rig.app().start_exit();
    rig.turn();
    rig.turn();
    assert!(rig.shows("Save the script first?"));
    assert!(!rig.app().exiting);
    rig.click("Keep editing");
    rig.turn();
    assert!(rig.app().dialog.is_none());
    assert!(!rig.app().exiting);

    rig.app().start_exit();
    rig.turn();
    rig.turn();
    rig.click("Save and close");
    rig.wait(|app| app.exiting || app.may_close);
    rig.settle();
    let kept = saved(&mut rig).into_iter().find(|s| s.id == id).unwrap();
    assert_eq!(kept.body, "print('last')");
}

#[test]
fn a_chosen_file_is_added_to_the_library() {
    let mut rig = Rig::with_host();
    open(&mut rig);
    let file = tempfile::tempdir().unwrap();
    let path = file.path().join("My Farm.luau");
    std::fs::write(&path, "print('from a file')\n").unwrap();
    let chosen = path.clone();
    rig.app().platform.pick_script_file = Arc::new(move || Some(chosen.clone()));
    rig.click("Import\u{2026}");
    rig.wait(|app| !app.script_view.library.is_empty());
    rig.settle();
    let kept = &saved(&mut rig)[0];
    assert_eq!(kept.name, "My Farm");
    assert_eq!(kept.body, "print('from a file')\n");

    // The same name again becomes a different one.
    let again = path.clone();
    rig.app().platform.pick_script_file = Arc::new(move || Some(again.clone()));
    rig.click("Import\u{2026}");
    rig.wait(|app| app.script_view.library.len() == 2);
    rig.settle();
    let names: Vec<String> = saved(&mut rig).into_iter().map(|s| s.name).collect();
    assert!(names.contains(&"My Farm 2".to_owned()), "{names:?}");
}
