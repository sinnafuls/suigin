//! Keeping the PC awake needs its notice.

use super::*;
use crate::app::Tab;
use crate::dialog::Risk;

#[test]
fn keeping_awake_needs_the_notice_and_the_config_text_cannot_turn_it_on() {
    let mut rig = Rig::new();
    rig.app().open_settings(Tab::General);
    rig.app().toggle_risky(Risk::KeepAwake, true);
    assert!(matches!(
        rig.app().dialog,
        Some(Dialog::Risk(Risk::KeepAwake))
    ));
    assert!(!rig.app().settings.power.on());
    rig.app().accept_risk();
    rig.wait(|app| app.settings.power.on());

    rig.app().toggle_risky(Risk::KeepAwake, false);
    rig.wait(|app| !app.settings.power.on());
    rig.app().open_settings(Tab::Config);
    rig.turn();
    rig.turn();
    let text = rig.app().config.text.clone();
    assert!(text.contains("hide_usernames"), "the text was built");
    assert!(!text.contains("keep_awake") && !text.contains("keep_screen_on"));
}
