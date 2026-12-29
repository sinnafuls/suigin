//! Keeping the PC awake, under General.

use eframe::egui::Ui;

use super::{flag, risky};
use crate::app::App;
use crate::dialog::Risk;
use crate::widgets::section;

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let on = app.settings.power.on();
    section(ui, "Sleep", |ui| {
        let title = "Keep the PC awake";
        let about = "While a client is open, a timed switch is on or launches wait.";
        risky(app, ui, Risk::KeepAwake, on, title, about);
        ui.add_enabled_ui(on, |ui| {
            flag(
                ui,
                "Keep the screen on too",
                "",
                &mut app.editing.power.keep_screen_on,
            );
        });
    });
}
