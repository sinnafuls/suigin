//! Settings, Privacy.

use ram_browser::BrowserHost;

use super::*;
use crate::app::Tab;
use crate::dialog::Risk;

const CLEAN: &str = "Turn on: Clean accounts out of Roblox's files";

fn open(rig: &mut Rig) {
    rig.app().open_settings(Tab::Privacy);
    rig.turn();
    rig.turn();
}

#[test]
fn cleaning_needs_the_notice_and_names_both_files() {
    let mut rig = Rig::new();
    open(&mut rig);
    rig.click(CLEAN);
    assert!(matches!(
        rig.app().dialog,
        Some(Dialog::Risk(Risk::Privacy))
    ));
    assert!(rig.shows("RobloxCookies.dat") && rig.shows("appStorage.json"));
    assert!(!rig.app().settings.privacy.enabled);
    rig.click("Keep it off");
    rig.settle();
    assert!(!rig.app().settings.privacy.enabled);

    rig.click(CLEAN);
    rig.click("I understand, turn it on");
    rig.wait(|app| app.settings.privacy.on());
    let privacy = rig.app().settings.privacy;
    assert!(!privacy.resets_install_ids() && !privacy.closes_tray());
}

#[test]
fn each_further_switch_has_its_own_notice() {
    let mut rig = Rig::new();
    for risk in [Risk::Privacy, Risk::InstallIds, Risk::CloseTray] {
        rig.app().toggle_risky(risk, true);
        rig.app().accept_risk();
        rig.settle();
    }
    let privacy = rig.app().settings.privacy;
    assert!(privacy.resets_install_ids() && privacy.closes_tray());
    rig.app().toggle_risky(Risk::Privacy, false);
    rig.settle();
    let privacy = rig.app().settings.privacy;
    assert!(!privacy.resets_install_ids() && !privacy.closes_tray());
}

#[test]
fn leftover_profiles_are_counted_and_deleted() {
    let mut rig = Rig::new();
    let profiles = tempfile::tempdir().unwrap();
    let known = profiles.path().join(rig.id(0).to_string());
    let gone = profiles.path().join(AccountId::random().to_string());
    std::fs::create_dir(&known).unwrap();
    std::fs::create_dir(&gone).unwrap();
    rig.app().platform.browser = Some(BrowserHost::new(profiles.path(), None));
    open(&mut rig);
    rig.wait(|app| app.services.page.privacy.leftovers == Some(1));
    rig.click("Delete leftover profiles");
    rig.wait(|app| app.services.page.privacy.leftovers == Some(0));
    assert!(known.is_dir() && !gone.exists());
}

#[test]
fn an_accounts_browser_can_be_cleared() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    let profiles = tempfile::tempdir().unwrap();
    let folder = profiles.path().join(id.to_string());
    std::fs::create_dir(&folder).unwrap();
    rig.app().platform.browser = Some(BrowserHost::new(profiles.path(), None));
    rig.app().clear_browser(id);
    rig.settle();
    assert!(!folder.exists());
}
