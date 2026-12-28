//! Window arranging, global hotkeys, per-client limits and the status post.
//! Everything here is off until the user turns it on.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

/// In which order "Arrange windows" fills the grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GridOrder {
    /// Oldest client first.
    #[default]
    Started,
    /// The order of the account list.
    Manual,
    Name,
    /// Most recently used first.
    LastUsed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemSettings {
    /// A saved window position wins over this.
    pub window_size: Option<WindowSize>,
    /// Windows in one row of the grid. `None` picks by the count.
    pub per_row: Option<u32>,
    /// Pixels between windows of the grid.
    pub gap: u32,
    pub order: GridOrder,
    pub name_in_title: bool,
    pub hotkeys: bool,
    pub close_hotkey: String,
    pub arrange_hotkey: String,
    /// Logical processors each client may use.
    pub cpu_limit: Option<u32>,
    pub mute: bool,
    /// Minutes between status posts to the Discord webhook.
    pub status_every: Option<u32>,
    /// Takes the minimise and maximise buttons off client windows.
    pub hide_window_buttons: bool,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            window_size: None,
            per_row: None,
            gap: 0,
            order: GridOrder::Started,
            name_in_title: false,
            hotkeys: false,
            close_hotkey: "Ctrl+Alt+R".to_owned(),
            arrange_hotkey: "Ctrl+Alt+Q".to_owned(),
            cpu_limit: None,
            mute: false,
            status_every: None,
            hide_window_buttons: false,
        }
    }
}

/// What an account is left out of. Nothing here can turn something on that the
/// settings have off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchOverride {
    /// The watcher's rules, timed restarts included, never close its client.
    pub skip_rules: bool,
    /// Its client's memory is never read.
    pub skip_memory_scan: bool,
}

/// An account's own choices. `None` follows the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientOverride {
    /// 0 is no limit.
    pub cpu_limit: Option<u32>,
    pub mute: Option<bool>,
}

impl ClientOverride {
    pub fn cpu_limit(self, settings: &SystemSettings) -> Option<u32> {
        self.cpu_limit.or(settings.cpu_limit).filter(|&n| n > 0)
    }

    pub fn muted(self, settings: &SystemSettings) -> bool {
        self.mute.unwrap_or(settings.mute)
    }
}

#[cfg(test)]
mod tests {
    use crate::account::Account;
    use crate::settings::Settings;

    use super::*;

    #[test]
    fn data_written_before_these_settings_still_opens_with_them_off() {
        let old = r#"{"general":{},"launch":{"fps_cap":60},"watch":{},"notifications":{}}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.system, SystemSettings::default());
        assert_eq!(settings.launch.fps_cap, Some(60));
        let system = settings.system;
        assert!(!system.hotkeys && !system.mute && !system.name_in_title);
        assert_eq!(
            (system.window_size, system.cpu_limit, system.status_every),
            (None, None, None)
        );
        let account: Account = serde_json::from_str(r#"{"username":"fake"}"#).unwrap();
        assert_eq!(account.client, ClientOverride::default());
    }

    #[test]
    fn an_account_overrides_the_settings() {
        let settings = SystemSettings {
            cpu_limit: Some(4),
            mute: true,
            ..SystemSettings::default()
        };
        let follows = ClientOverride::default();
        assert_eq!(follows.cpu_limit(&settings), Some(4));
        assert!(follows.muted(&settings));
        let own = ClientOverride {
            cpu_limit: Some(0),
            mute: Some(false),
        };
        assert_eq!(own.cpu_limit(&settings), None);
        assert!(!own.muted(&settings));
    }
}
