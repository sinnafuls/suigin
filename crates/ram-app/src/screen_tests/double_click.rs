//! What a double click on an account does.

use super::*;

/// Two clicks on the account's row, close enough to count as one double click.
fn double_click(rig: &mut Rig, name: &str) {
    // The row says more than the name; the tick box beside it starts otherwise.
    let row = format!("{name}, ");
    let at = rig
        .harness
        .query_all_by_label_contains(&row)
        .next()
        .unwrap()
        .rect()
        .center();
    let events = &mut rig.harness.input_mut().events;
    events.push(egui::Event::PointerMoved(at));
    for pressed in [true, false, true, false] {
        events.push(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    rig.harness.step();
    rig.turn();
    rig.turn();
}

fn launch_on_double_click(rig: &mut Rig) {
    let engine = Arc::clone(&rig.app().engine);
    let mut settings = engine.settings().unwrap();
    settings.general.double_click_launch = true;
    rig.runtime.block_on(engine.set_settings(settings)).unwrap();
    rig.app().refetch();
    rig.wait(|app| app.settings.general.double_click_launch);
}

#[test]
fn it_edits_the_alias_unless_told_otherwise() {
    let mut rig = Rig::new(true);
    assert!(!rig.app().settings.general.double_click_launch);
    double_click(&mut rig, "zz_two");
    rig.settle();
    assert!(rig.harness.ctx.text_edit_focused());
    assert_eq!(*rig.launcher.started.lock().unwrap(), 0);
}

#[test]
fn it_launches_that_account_when_set_to() {
    let mut rig = Rig::new(true);
    launch_on_double_click(&mut rig);
    double_click(&mut rig, "zz_two");
    rig.settle();
    rig.scan(|app| app.running.len() == 1);
    assert_eq!(*rig.launcher.started.lock().unwrap(), 1);
    let id = rig.id(1);
    assert!(rig.app().instances.contains_key(&id));
}

#[test]
fn a_protected_account_is_asked_about() {
    let mut rig = Rig::new(true);
    launch_on_double_click(&mut rig);
    let id = rig.id(1);
    rig.app().set_protected(vec![id], true);
    rig.settle();
    rig.wait(|app| app.accounts[1].protected);
    double_click(&mut rig, "zz_two");
    assert!(rig.shows("Launch zz_two?"));
    assert_eq!(*rig.launcher.started.lock().unwrap(), 0);
}
