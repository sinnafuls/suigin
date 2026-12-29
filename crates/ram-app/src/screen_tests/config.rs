//! The Config page of the settings.

use super::*;
use crate::app::Tab;

fn open(rig: &mut Rig) {
    rig.app().open_settings(Tab::Config);
    rig.turn();
}

fn set_delay(rig: &mut Rig, delay: &str) {
    let text = &mut rig.app().config.text;
    let from = text.find("\ndelay = ").unwrap() + 1;
    let to = from + text[from..].find('\n').unwrap();
    text.replace_range(from..to, &format!("delay = {delay}"));
    rig.turn();
}

fn delay(rig: &Rig) -> Duration {
    rig.engine.settings().unwrap().launch.delay
}

#[test]
fn ctrl_s_saves_the_text() {
    let mut rig = Rig::new(false);
    open(&mut rig);
    set_delay(&mut rig, "42");
    assert_eq!(delay(&rig), Duration::ZERO);
    rig.harness.key_press_modifiers(Modifiers::CTRL, Key::S);
    rig.turn();
    rig.wait(|app| app.settings.launch.delay == Duration::from_secs(42));
    assert_eq!(delay(&rig), Duration::from_secs(42));
    assert!(!rig.app().config.changed());
}

#[test]
fn a_text_with_an_error_is_not_saved() {
    let mut rig = Rig::new(false);
    open(&mut rig);
    set_delay(&mut rig, "99999");
    assert!(!rig.app().save_config());
    rig.turn();
    assert_eq!(delay(&rig), Duration::ZERO);
    assert!(rig.app().config.changed());
    assert_eq!(rig.app().config.editor.problems.len(), 1);
}

#[test]
fn closing_asks_about_unsaved_text() {
    let mut rig = Rig::new(false);
    open(&mut rig);
    set_delay(&mut rig, "42");
    rig.app().start_exit();
    assert!(matches!(rig.app().dialog, Some(Dialog::ConfigUnsaved)));
    assert!(!rig.app().exiting);
    rig.turn();
    rig.turn();
    rig.click("Close without saving");
    assert!(rig.app().exiting || rig.app().may_close);
    assert_eq!(delay(&rig), Duration::ZERO);
}
