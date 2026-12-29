//! The global hotkeys against the group hotkeys.

use ram_core::groups::GroupConfig;
use ram_core::system::SystemSettings;

use super::hotkeys;
use super::shell::Action;
use super::system;

fn on() -> SystemSettings {
    SystemSettings {
        hotkeys: true,
        ..SystemSettings::default()
    }
}

fn group(hotkey: &str) -> GroupConfig {
    GroupConfig {
        group: "Fake farm".to_owned(),
        hotkey: Some(hotkey.to_owned()),
        ..GroupConfig::default()
    }
}

#[test]
fn they_are_off_until_turned_on_and_read_like_group_hotkeys() {
    assert!(system::wanted(&SystemSettings::default()).is_empty());
    let wanted = system::wanted(&on());
    assert_eq!(wanted.len(), 2);
    assert_eq!(wanted[0], (Action::CloseClient, "Ctrl+Alt+R".to_owned()));
    assert_eq!(wanted[1], (Action::Arrange, "Ctrl+Alt+Q".to_owned()));
    assert!(
        wanted
            .iter()
            .all(|(_, text)| hotkeys::parse(text).is_some())
    );
}

#[test]
fn a_clash_is_found_and_the_group_keeps_its_keys() {
    let taken = hotkeys::parse("Ctrl+Alt+R").unwrap();
    let farm = Action::Launch("Fake farm".to_owned());
    let keys = [(farm, taken)];
    assert!(system::taken(&Action::CloseClient, taken, &keys));
    let other = Action::Launch("Other".to_owned());
    assert!(!system::taken(&other, taken, &keys));
    assert_eq!(system::problem(&on(), &[group("Ctrl+Alt+1")]), None);
    let clash = system::problem(&on(), &[group("Ctrl+Alt+R")]).unwrap();
    assert!(clash.contains("Fake farm"), "{clash}");
    let same = SystemSettings {
        arrange_hotkey: "Ctrl+Alt+R".to_owned(),
        ..on()
    };
    assert!(system::problem(&same, &[]).is_some());
    let unreadable = SystemSettings {
        close_hotkey: "R".to_owned(),
        ..on()
    };
    assert!(system::problem(&unreadable, &[]).is_some());
}
