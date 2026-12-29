//! The global hotkeys for client windows. They are registered after those that
//! launch groups, which keep their keys.

use std::sync::Arc;

use ram_core::account::GroupKey;
use ram_core::groups::GroupConfig;
use ram_core::system::SystemSettings;
use ram_watch::layout::Spread;

use super::hotkeys::{self, Hotkey};
use super::shell::Action;
use crate::app::App;
use crate::background::update;

/// What to register for the settings.
pub(crate) fn wanted(settings: &SystemSettings) -> Vec<(Action, String)> {
    if !settings.hotkeys {
        return Vec::new();
    }
    [
        (Action::CloseClient, &settings.close_hotkey),
        (Action::Arrange, &settings.arrange_hotkey),
    ]
    .into_iter()
    .filter(|(_, text)| !text.trim().is_empty())
    .map(|(action, text)| (action, text.trim().to_owned()))
    .collect()
}

/// What one of ours does, or `None` for launching a group.
pub(crate) fn words(action: &Action) -> Option<&'static str> {
    match action {
        Action::CloseClient => Some("closing the client in front"),
        Action::Arrange => Some("arranging windows"),
        Action::Launch(_) => None,
    }
}

/// Whether one of ours asks for keys that are already in `keys`.
pub(crate) fn taken(action: &Action, key: Hotkey, keys: &[(Action, Hotkey)]) -> bool {
    words(action).is_some() && keys.iter().any(|(_, other)| *other == key)
}

/// What is wrong with the hotkeys as typed, for the settings page.
pub(crate) fn problem(settings: &SystemSettings, groups: &[GroupConfig]) -> Option<String> {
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
        let group = groups
            .iter()
            .find(|c| key.is_some() && c.hotkey.as_deref().and_then(hotkeys::parse) == key);
        if let Some(group) = group {
            let name = GroupKey::parse(&group.group).name;
            return Some(format!(
                "{text} already launches the group {name}. The group keeps it."
            ));
        }
    }
    (close.is_some() && close == arrange)
        .then(|| "Both have the same hotkey. Only the first works.".to_owned())
}

impl App {
    pub(crate) fn run_action(&mut self, action: Action) {
        match action {
            Action::Arrange => self.arrange(Spread::All),
            Action::CloseClient => {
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
            Action::Launch(group) => self.launch_group(group),
        }
    }
}
