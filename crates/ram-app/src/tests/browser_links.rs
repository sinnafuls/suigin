//! "Open browser at…" and "Copy launch link".

use egui::OutputCommand;
use ram_browser::BrowserHost;

use super::*;

/// A helper that is not there, so no window can open and every try is reported.
fn without_a_helper(rig: &mut Rig) {
    let folder = std::env::temp_dir().join("suigin-test-no-browser-at");
    let helper = folder.join("no-such-helper.exe");
    rig.app().platform.browser = Some(BrowserHost::new(&folder, Some(helper)));
}

fn rig_of(count: u64) -> Rig {
    let vault = Arc::new(FlakyVault::default());
    let mut data = VaultData {
        accounts: (1..=count)
            .map(|n| record(2000 + n, &format!("zz_{n}"), "", "Default"))
            .collect(),
        ..VaultData::default()
    };
    data.settings.general.show_presence = false;
    data.settings.general.show_images = false;
    vault.save(&data, &VaultKey::WindowsUser).unwrap();
    let mut rig = Rig::open(vault);
    rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
    rig
}

fn ask(rig: &mut Rig, address: &str) {
    rig.app().open_browser_at_dialog();
    let Some(Dialog::BrowserAt(dialog)) = &mut rig.app().dialog else {
        panic!("no dialog");
    };
    address.clone_into(&mut dialog.text);
    rig.app().submit_browser_at();
    rig.turn();
    rig.turn();
}

fn select_all(rig: &mut Rig) {
    press(rig, egui::Modifiers::CTRL, egui::Key::A);
}

#[test]
fn a_refused_address_sends_nothing() {
    let mut rig = rig_of(2);
    without_a_helper(&mut rig);
    select_all(&mut rig);
    ask(&mut rig, "https://evil.example/");
    assert!(rig.shows("nothing was sent"));
    assert!(matches!(rig.app().dialog, Some(Dialog::BrowserAt(_))));
    rig.settle();
    assert!(rig.app().notices.is_empty());
}

#[test]
fn each_selected_account_is_tried_even_when_others_fail() {
    let mut rig = rig_of(2);
    without_a_helper(&mut rig);
    select_all(&mut rig);
    ask(&mut rig, "123");
    assert!(rig.app().dialog.is_none());
    rig.wait(|app| app.notices.len() == 2);
    for name in ["zz_1:", "zz_2:"] {
        assert!(
            rig.app()
                .notices
                .iter()
                .any(|n| n.text.message.starts_with(name))
        );
    }
}

#[test]
fn more_than_five_windows_are_asked_about_first() {
    let mut rig = rig_of(6);
    without_a_helper(&mut rig);
    select_all(&mut rig);
    ask(&mut rig, "123");
    assert!(rig.shows("Open 6 browser windows?"));
    assert!(rig.app().notices.is_empty());
    rig.click("Open 6 windows");
    rig.wait(|app| app.notices.len() == 6);
    assert!(rig.app().dialog.is_none());
}

#[test]
fn the_account_menu_opens_the_dialog() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.app().selection.set(id);
    rig.app().row_menu = true;
    rig.turn();
    rig.turn();
    rig.click("Open browser at\u{2026}");
    assert!(matches!(
        &rig.app().dialog,
        Some(Dialog::BrowserAt(d)) if d.accounts == [id]
    ));
}

/// What was copied as ordinary text.
fn copy_link(rig: &mut Rig) -> Option<String> {
    let ctx = rig.harness.ctx.clone();
    rig.app().copy_launch_link(&ctx);
    rig.harness.step();
    let commands = &rig.harness.output().platform_output.commands;
    commands.iter().find_map(|command| match command {
        OutputCommand::CopyText(text) => Some(text.clone()),
        _ => None,
    })
}

#[test]
fn a_public_link_is_ordinary_text_and_a_private_one_is_held() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.app().selection.set(id);
    "1818".clone_into(&mut rig.app().launch.game);
    assert_eq!(
        copy_link(&mut rig).as_deref(),
        Some("roblox://placeId=1818")
    );
    assert_eq!(*rig.clipboard.lock().unwrap(), "");

    "https://www.roblox.com/games/1818/x?privateServerLinkCode=FAKE-CODE"
        .clone_into(&mut rig.app().launch.server);
    assert_eq!(copy_link(&mut rig), None);
    rig.turn();
    assert_eq!(
        *rig.clipboard.lock().unwrap(),
        "roblox://placeId=1818&linkCode=FAKE-CODE"
    );
    rig.advance(Duration::from_secs(61));
    assert_eq!(*rig.clipboard.lock().unwrap(), "");
    assert!(rig.api.calls().is_empty(), "{:?}", rig.api.calls());
}

#[test]
fn without_a_target_the_user_is_told() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.app().selection.set(id);
    assert_eq!(copy_link(&mut rig), None);
    assert!(rig.shows("has no saved game"));
}
