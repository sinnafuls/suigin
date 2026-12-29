//! Says so when the client the user chose cannot be used. The launch then
//! starts the one found on this PC.

use ram_core::settings::LaunchSettings;
use ram_core::{Event, Severity};

use super::{Clients, lock};
use crate::Engine;

impl Engine {
    /// Once per chosen path, until it works again.
    pub(super) fn check_client_path(&self, clients: &Clients, settings: &LaunchSettings) {
        let used = settings.client_path_accepted && !settings.use_protocol_handler;
        let broken = settings
            .client_path
            .as_ref()
            .filter(|path| used && !ram_launch::usable_client(path));
        let mut said = lock(&clients.said_client_path);
        if broken.is_some() && said.as_ref() != broken {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: "The chosen Roblox client is missing or cannot be used, so the \
                          installed one is started."
                    .to_owned(),
                next_step: Some("Choose it again in Settings, Launching.".to_owned()),
            });
        }
        *said = broken.cloned();
    }
}
