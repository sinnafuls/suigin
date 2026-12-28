//! The global hotkeys for client windows. They are registered with the session
//! hotkeys, under ids no session can have.

use std::sync::Arc;

use ram_core::settings::Session;
use ram_core::system::SystemSettings;
use ram_watch::layout::Spread;
use uuid::Uuid;

use super::hotkeys::{self, Hotkey};
use crate::app::App;
use crate::background::update;

/// Session ids are random (version 4), so these are never one of them.
pub(crate) const CLOSE_CLIENT: Uuid = Uuid::from_u128(u128::MAX - 1);
pub(crate) const ARRANGE: Uuid = Uuid::from_u128(u128::MAX - 2);

/// What to register for the settings.
pub(crate) fn wanted(settings: &SystemSettings) -> Vec<(Uuid, String)> {
    if !settings.hotkeys {
        return Vec::new();
    }
    [
        (CLOSE_CLIENT, &settings.close_hotkey),
        (ARRANGE, &settings.arrange_hotkey),
    ]
    .into_iter()
    .filter(|(_, text)| !text.trim().is_empty())
    .map(|(id, text)| (id, text.trim().to_owned()))
    .collect()
}

/// What a global hotkey does, or `None` for a session's.
pub(crate) fn action(id: Uuid) -> Option<&'static str> {
    match id {
        CLOSE_CLIENT => Some("closing the client in front"),
        ARRANGE => Some("arranging windows"),
        _ => None,
    }
}

/// Whether one of ours asks for keys that are already in `keys`.
pub(crate) fn taken(id: Uuid, key: Hotkey, keys: &[(Uuid, Hotkey)]) -> bool {
    action(id).is_some() && keys.iter().any(|(_, other)| *other == key)
}

/// What is wrong with the hotkeys as typed, for the settings page.
pub(crate) fn problem(settings: &SystemSettings, sessions: &[Session]) -> Option<String> {
    let close = hotkeys::parse(settings.close_hotkey.trim());
    let arrange = hotkeys::parse(settings.arrange_hotkey.trim());
    let typed = [
        (close, &settings.close_hotkey),
        (arrange, &settings.arrange_hotkey),
    ];
    for (key, text) in typed {
        let text = text.trim();
        if key.is_none() && !text.is_empty() {
            return Some(format!(
                "{text} is not a hotkey. Write it like Ctrl+Alt+R or F9."
            ));
        }
        let session = sessions.iter().find(|session| {
            key.is_some() && session.hotkey.as_deref().and_then(hotkeys::parse) == key
        });
        if let Some(session) = session {
            return Some(format!(
                "{text} already starts the session {}. The session keeps it.",
                session.name
            ));
        }
    }
    (close.is_some() && close == arrange)
        .then(|| "Both have the same hotkey. Only the first works.".to_owned())
}

impl App {
    pub(crate) fn global_hotkey(&mut self, id: Uuid) {
        match id {
            ARRANGE => self.arrange(Spread::All),
            CLOSE_CLIENT => {
                let engine = Arc::clone(&self.engine);
                self.background.read(async move {
                    let done = engine.close_foreground_client().await;
                    update(move |app| {
                        if let Err(error) = done {
                            app.report(&error);
                        }
                    })
                });
            }
            session => self.start_session(session),
        }
    }
}
