//! When running clients are closed.

use std::time::Duration;

use eframe::egui::{self, Ui};
use ram_core::memory::{MAX_MESSAGE_CHARS, MAX_MESSAGES, MIN_MESSAGE_CHARS};
use ram_core::settings::MemoryScanSettings;

use super::{flag, optional, risky, seconds};
use crate::app::App;
use crate::dialog::Risk;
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
            flag(
                ui,
                "Its window stops responding",
                "For 30 seconds.",
                &mut watch.close_not_responding,
            );
            let mut after = watch.close_unjoined_after.map(|d| d.as_secs());
            optional(
                ui,
                (
                    "It has not joined a game after",
                    "Only clients started here, once their log is found.",
                ),
                &mut after,
                180,
                30..=3600,
                " seconds",
            );
            watch.close_unjoined_after = after.map(Duration::from_secs);
            optional(
                ui,
                (
                    "The PC's memory is this full",
                    "Closes the client that uses the most.",
                ),
                &mut watch.close_above_memory_load,
                90,
                50..=99,
                " %",
            );
            setting_row(ui, "Wait between memory closes", "", |ui, label| {
                ui.add_enabled_ui(watch.close_above_memory_load.is_some(), |ui| {
                    seconds(ui, label, &mut watch.memory_cooldown, 10..=3600);
                });
            });
        });
    });
    section(ui, "On a timer", |ui| {
        ui.add_enabled_ui(watch.enabled, |ui| {
            optional(
                ui,
                (
                    "Restart each client every",
                    "Joins the same game again. Accounts can differ.",
                ),
                &mut watch.restart_every_hours,
                6,
                1..=168,
                " hours",
            );
            flag(
                ui,
                "Close clients after a time",
                "They are not relaunched.",
                &mut watch.timed_close,
            );
            ui.add_enabled_ui(watch.timed_close, |ui| {
                setting_row(ui, "Close after", "", |ui, label| {
                    let mut minutes = watch.timed_close_after.as_secs() / 60;
                    let field = egui::DragValue::new(&mut minutes)
                        .range(1..=6000)
                        .suffix(" minutes");
                    if ui.add(field).labelled_by(label).changed() {
                        watch.timed_close_after = Duration::from_secs(minutes * 60);
                    }
                });
                flag(
                    ui,
                    "Close all of them together",
                    "Otherwise each after its own time.",
                    &mut watch.timed_close_all,
                );
            });
        });
    });
    section(ui, "Other", |ui| {
        let mut every = watch.minimise_every.map(|d| d.as_secs());
        let title = "Minimise all clients every";
        optional(ui, (title, ""), &mut every, 30, 2..=3000, " seconds");
        watch.minimise_every = every.map(Duration::from_secs);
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
    memory(app, ui);
}

/// The opt-in look into the memory of clients.
fn memory(app: &mut App, ui: &mut Ui) {
    let on = app.editing.memory.on();
    section(ui, "Messages in client memory", |ui| {
        let about = if on {
            "On. A client that shows a ban or security check message is closed."
        } else {
            "Off. No client memory is read."
        };
        let title = "Look for messages in clients";
        risky(app, ui, Risk::MemoryScan, on, title, about);
        ui.add_enabled_ui(on, |ui| {
            let how = &mut app.editing.memory;
            setting_row(ui, "Look every", "", |ui, label| {
                let shortest = MemoryScanSettings::SHORTEST_INTERVAL.as_secs();
                seconds(ui, label, &mut how.interval, shortest..=600);
            });
            egui::Frame::new().inner_margin(12).show(ui, |ui| {
                let mut text = how.messages.join("\n");
                let edit = egui::TextEdit::multiline(&mut text)
                    .desired_rows(2)
                    // Less the margins of the field.
                    .desired_width(ui.available_width() - 18.0);
                let name = "Also close on these messages, one per line";
                if widgets::labelled(ui, name, edit).changed() {
                    let lines = text.split('\n').take(MAX_MESSAGES);
                    how.messages = lines
                        .map(|line| line.chars().take(MAX_MESSAGE_CHARS).collect())
                        .collect();
                }
                let words = format!(
                    "Exact text, {MIN_MESSAGE_CHARS} to {MAX_MESSAGE_CHARS} characters, \
                     at most {MAX_MESSAGES}."
                );
                widgets::hint(ui, &words);
            });
        });
    });
}
