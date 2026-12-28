//! Account states, pasted lines and the renewal notice in the window.

use ram_core::{ApiError, StateKind};

use super::*;
use crate::app::NoticeAction;
use crate::paste::Outcome;

fn saved(rig: &Rig) -> VaultData {
    rig.vault.open(&VaultKey::WindowsUser).unwrap()
}

#[test]
fn renewing_sign_ins_needs_its_notice_first() {
    let mut rig = Rig::new();
    // Tall enough for the whole page: a button below the fold takes no click.
    rig.harness.set_size(egui::vec2(1100.0, 1400.0));
    rig.app().open_settings(Tab::General);
    rig.turn();
    rig.turn();
    let turn_on = "Turn on: Renew old sign-ins by itself";
    rig.click(turn_on);
    assert!(matches!(
        rig.app().dialog,
        Some(Dialog::Risk(Risk::AutoRefresh))
    ));
    assert!(rig.shows("signed out on every other device"));
    assert!(rig.shows("not yet been confirmed to work on live Roblox"));
    rig.click("Keep it off");
    rig.settle();
    assert!(!saved(&rig).settings.general.auto_refresh_cookies);

    rig.click(turn_on);
    rig.click("I understand, turn it on");
    rig.settle();
    let general = saved(&rig).settings.general;
    assert!(general.auto_refresh_cookies && general.auto_refresh_risk_accepted);
}

#[test]
fn a_security_check_is_shown_and_offers_the_browser_once() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.api
        .fail_next(ApiError::ChallengeRequired { kind: None });
    rig.app().check_health(vec![id]);
    rig.settle();
    let kind = rig.app().accounts[0].state.kind;
    assert_eq!(kind, StateKind::NeedsSecurityCheck);
    assert!(rig.shows("Security check"));
    let offers: Vec<_> = rig
        .app()
        .notices
        .iter()
        .filter(|n| n.action == Some(NoticeAction::OpenBrowser(id)))
        .collect();
    assert_eq!(offers.len(), 1);
}

#[test]
fn pasted_lines_keep_their_breaks_in_the_one_line_field() {
    let mut rig = Rig::new();
    rig.app().open_cookie(None);
    rig.turn();
    rig.turn();
    rig.harness.get_by_label("Cookie").focus();
    rig.turn();
    let text = "zz_alpha:pass word:_|WARNING:-FAKE-COOKIE-1001\r\nnonsense here\r\n";
    rig.harness
        .input_mut()
        .events
        .push(egui::Event::Paste(text.to_owned()));
    rig.turn();
    rig.app().submit_cookie();
    rig.settle();
    let Some(Dialog::Cookie(dialog)) = &rig.app().dialog else {
        panic!("no cookie dialog");
    };
    let added: Vec<_> = dialog
        .lines
        .iter()
        .map(|line| matches!(line.outcome, Outcome::Added { .. }))
        .collect();
    // The first line whole, then each word of the bad one.
    assert_eq!(added, [true, false, false]);
    assert!(!rig.painted().contains("pass word"));
}
