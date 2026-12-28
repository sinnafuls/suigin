//! The global hotkeys against the session hotkeys.

use ram_core::settings::Session;
use ram_core::system::SystemSettings;
use uuid::Uuid;

use super::hotkeys;
use super::system::{self, ARRANGE, CLOSE_CLIENT};

fn on() -> SystemSettings {
    SystemSettings {
        hotkeys: true,
        ..SystemSettings::default()
    }
}

fn session(hotkey: &str) -> Session {
    Session {
        id: Uuid::from_u128(1),
        name: "Fake farm".to_owned(),
        entries: Vec::new(),
        hotkey: Some(hotkey.to_owned()),
        pool: None,
        mode: Default::default(),
        rotation: Default::default(),
    }
}

#[test]
fn they_are_off_until_turned_on_and_read_like_session_hotkeys() {
    assert!(system::wanted(&SystemSettings::default()).is_empty());
    let wanted = system::wanted(&on());
    assert_eq!(wanted.len(), 2);
    assert_eq!(wanted[0], (CLOSE_CLIENT, "Ctrl+Alt+R".to_owned()));
    assert_eq!(wanted[1], (ARRANGE, "Ctrl+Alt+Q".to_owned()));
    assert!(
        wanted
            .iter()
            .all(|(_, text)| hotkeys::parse(text).is_some())
    );
}

#[test]
fn a_clash_is_found_and_the_session_keeps_its_keys() {
    let taken = hotkeys::parse("Ctrl+Alt+R").unwrap();
    let keys = [(Uuid::from_u128(1), taken)];
    assert!(system::taken(CLOSE_CLIENT, taken, &keys));
    assert!(!system::taken(Uuid::from_u128(2), taken, &keys));
    assert_eq!(system::problem(&on(), &[session("Ctrl+Alt+1")]), None);
    let clash = system::problem(&on(), &[session("Ctrl+Alt+R")]).unwrap();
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
