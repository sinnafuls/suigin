//! Client windows, global hotkeys and what each client may use.

use eframe::egui::{self, Ui};
use ram_core::system::{GridOrder, WindowSize};

use super::{flag, number, optional};
use crate::app::App;
use crate::icons::Icon;
use crate::services::system;
use crate::widgets::{self, Item, Tone, section, setting_row, switch};

const ORDERS: [(GridOrder, &str); 4] = [
    (GridOrder::Started, "When started"),
    (GridOrder::Manual, "Account list"),
    (GridOrder::Name, "Name"),
    (GridOrder::LastUsed, "Last used"),
];

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let settings = &mut app.editing.system;
    section(ui, "Window size", |ui| {
        let title = "Give new windows one size";
        let about = "Once, when a client starts. A saved position wins over it. \
                     Arrange windows moves every window.";
        setting_row(ui, title, about, |ui, label| {
            let mut on = settings.window_size.is_some();
            let mut size = settings.window_size.unwrap_or(WindowSize {
                width: 800,
                height: 600,
            });
            ui.add_enabled_ui(on, |ui| {
                let wide = egui::DragValue::new(&mut size.width).range(200..=7680);
                let changed = ui.add(wide).labelled_by(label).changed();
                ui.label("by");
                let high = egui::DragValue::new(&mut size.height).range(150..=4320);
                if ui.add(high).labelled_by(label).changed() || changed {
                    settings.window_size = Some(size);
                }
            });
            if switch(ui, &mut on, title).changed() {
                settings.window_size = on.then_some(size);
            }
        });
    });
    section(ui, "Arrange windows", |ui| {
        optional(
            ui,
            ("Windows in a row", "Otherwise by how many there are."),
            &mut settings.per_row,
            4,
            1..=20,
            "",
        );
        setting_row(ui, "Gap between windows", "", |ui, label| {
            number(ui, label, &mut settings.gap, 0..=200, " px");
        });
        setting_row(ui, "Order", "", |ui, _| {
            let current = ORDERS
                .iter()
                .find(|(order, _)| *order == settings.order)
                .map_or("", |o| o.1);
            widgets::select(ui, "Window order", current, Some(160.0), |ui| {
                for (order, name) in ORDERS {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        settings.order = order;
                    }
                }
            });
        });
        flag(
            ui,
            "Show the username in the window title",
            "The alias instead while usernames are hidden.",
            &mut settings.name_in_title,
        );
        flag(
            ui,
            "Hide minimise and maximise buttons",
            "On client windows, so that a click does not undo the arrangement.",
            &mut settings.hide_window_buttons,
        );
    });
    section(ui, "Hotkeys", |ui| {
        flag(
            ui,
            "Global hotkeys",
            "They work while another program is in front.",
            &mut settings.hotkeys,
        );
        for (title, about, text) in [
            (
                "Close the client in front",
                "Does nothing unless a Roblox client is in front.",
                &mut settings.close_hotkey,
            ),
            ("Arrange windows now", "", &mut settings.arrange_hotkey),
        ] {
            setting_row(ui, title, about, |ui, label| {
                ui.add_enabled_ui(settings.hotkeys, |ui| {
                    let edit = egui::TextEdit::singleline(text)
                        .hint_text("None")
                        .char_limit(32)
                        .desired_width(120.0);
                    widgets::field(ui, edit).labelled_by(label);
                });
            });
        }
    });
    if settings.hotkeys
        && let Some(problem) = system::problem(settings, &app.groups.data.configs)
    {
        ui.add_space(8.0);
        widgets::remark(ui, Icon::Warn, Tone::Warning, &problem);
    }
    section(ui, "Each client", |ui| {
        optional(
            ui,
            (
                "Limit its processors",
                "Spread across cores and clients. Accounts can differ.",
            ),
            &mut settings.cpu_limit,
            4,
            1..=256,
            " processors",
        );
        flag(
            ui,
            "Mute clients",
            "Only their own sound, never the PC's. Accounts can differ.",
            &mut settings.mute,
        );
    });
}
