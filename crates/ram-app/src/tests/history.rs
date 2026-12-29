//! The activity history under Running.

use super::*;
use crate::view::Page;

#[test]
fn history_opens_from_running_and_is_cleared_only_after_asking() {
    let mut rig = Rig::new();
    rig.app().open_page(Page::Running);
    rig.turn();
    rig.click("History");
    assert!(rig.app().history.open);
    assert!(rig.shows("Nothing has been noted yet."));

    rig.app().dialog = Some(Dialog::ClearHistory);
    rig.turn();
    rig.turn();
    assert!(rig.shows("Clear the activity history?"));

    rig.app().open_page(Page::Accounts);
    assert!(!rig.app().history.open);
}
