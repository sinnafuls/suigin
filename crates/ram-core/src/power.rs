//! Keeping the PC from sleeping while there is something to watch over.
//! Off until its notice is accepted.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerSettings {
    pub keep_awake: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub notice_accepted: bool,
    /// Also keep the screen on.
    pub keep_screen_on: bool,
}

impl PowerSettings {
    pub fn on(&self) -> bool {
        self.keep_awake && self.notice_accepted
    }
}

/// What is asked of Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wake {
    /// The PC may sleep as usual.
    #[default]
    Released,
    System,
    SystemAndScreen,
}

pub trait PowerControl: Send + Sync {
    /// Replaces what was asked before. `false` when Windows refused.
    fn keep(&self, wake: Wake) -> bool;
}
