//! "Check all sign-ins".

use super::*;
use crate::view::Page;

#[test]
fn every_account_is_asked_once_and_a_second_run_is_not_started() {
    let mut rig = Rig::new();
    let before = rig.count("validate");
    rig.app().open_page(Page::Settings);
    rig.turn();
    rig.click("Check all");
    rig.app().check_all();
    let id = rig.id(0);
    rig.app().check_health(vec![id]);
    rig.settle();
    let accounts = rig.app().accounts.len();
    assert_eq!(rig.count("validate") - before, accounts);
    assert!(rig.app().checking.is_none());
}

#[test]
fn the_palette_offers_it() {
    let mut rig = Rig::new();
    rig.app().open_palette();
    rig.turn();
    rig.turn();
    assert!(rig.shows("Check all sign-ins"));
}
