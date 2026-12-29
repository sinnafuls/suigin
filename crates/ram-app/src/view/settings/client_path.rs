//! A Roblox client of the user's choice.

use eframe::egui::Ui;

use super::risky;
use crate::app::App;
use crate::dialog::Risk;
use crate::widgets::{Button, section, setting_row};

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let launch = &app.editing.launch;
    let path = launch.client_path.clone();
    let on = launch.client_path_accepted;
    let (mut choose, mut remove) = (false, false);
    section(ui, "Roblox client", |ui| {
        let about = if on {
            "On. The chosen program is started; the installed one if it cannot be used."
        } else {
            "Off. The installed client is started."
        };
        risky(
            app,
            ui,
            Risk::ClientPath,
            on,
            "Start a client of your choice",
            about,
        );
        let about = path.as_ref().map_or_else(
            || "A RobloxPlayerBeta.exe on this PC. None chosen.".to_owned(),
            |path| path.display().to_string(),
        );
        setting_row(ui, "Client program", &about, |ui, _| {
            let button = Button::new("Choose\u{2026}").name("Choose the Roblox client");
            choose = ui.add(button).clicked();
            let button = Button::new("Remove").name("Remove the chosen Roblox client");
            remove = path.is_some() && ui.add(button).clicked();
        });
    });
    if choose {
        app.choose_client();
    }
    if remove {
        app.editing.launch.client_path = None;
    }
}
