//! When running clients are closed.

use std::time::Duration;

use eframe::egui::{self, Ui};

use super::{flag, optional, seconds};
use crate::app::App;
use crate::widgets::{self, section, setting_row, switch};

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let watch = &mut app.editing.watch;
    section(ui, "Rules", |ui| {
        flag(
            ui,
            "Close clients by these rules",
            "Whether an account is relaunched is set on the account.",
            &mut watch.enabled,
        );
    });
    section(ui, "Close a client when", |ui| {
        ui.add_enabled_ui(watch.enabled, |ui| {
            flag(
                ui,
                "It returns to the home screen",
                "",
                &mut watch.close_at_home,
            );
            let mut after = watch.close_disconnected_after.map(|d| d.as_secs());
            let title = "It is disconnected for";
            optional(ui, (title, ""), &mut after, 60, 5..=3600, " seconds");
            watch.close_disconnected_after = after.map(Duration::from_secs);
            optional(
                ui,
                ("It uses less memory than", "Usually means it has frozen."),
                &mut watch.close_below_memory_mb,
                200,
                1..=100_000,
                " MB",
            );
            let title = "Its window title is not";
            setting_row(ui, title, "", |ui, label| {
                let mut on = watch.close_unless_title.is_some();
                if let Some(expected) = &mut watch.close_unless_title {
                    let edit = egui::TextEdit::singleline(expected)
                        .hint_text("Window title")
                        .desired_width(120.0);
                    widgets::field(ui, edit).labelled_by(label);
                }
                if switch(ui, &mut on, title).changed() {
                    watch.close_unless_title = on.then(|| "Roblox".to_owned());
                }
            });
            optional(
                ui,
                ("There are more clients than", "The newest are closed."),
                &mut watch.max_instances,
                8,
                1..=100,
                "",
            );
        });
    });
    section(ui, "Other", |ui| {
        flag(
            ui,
            "Ignore clients already running at start",
            "The rules leave them open.",
            &mut watch.ignore_existing,
        );
        flag(
            ui,
            "Remember window positions",
            "",
            &mut watch.remember_windows,
        );
        setting_row(ui, "Look at clients every", "", |ui, label| {
            seconds(ui, label, &mut watch.scan_interval, 1..=60);
        });
    });
}
