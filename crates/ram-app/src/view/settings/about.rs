//! What this is, who it is based on, and new versions of it.

use eframe::egui::{self, Ui};

use super::error;
use crate::app::App;
use crate::services::UpdateState;
use crate::theme::Type;
use crate::widgets::{self, Button, section, setting_row};

const ORIGINAL: &str = "https://github.com/ic3w0lf22/Roblox-Account-Manager";
const SOURCE: &str = "https://github.com/sinnafuls/suigin";
const LICENCE: &str = "https://github.com/sinnafuls/suigin/blob/master/LICENSE";

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    widgets::text(ui, &format!("Suigin {}", env!("CARGO_PKG_VERSION")));
    updates(app, ui);
    pc(app, ui);
    super::reports::show(app, ui);
    let mut open = None;
    section(ui, "Credits", |ui| {
        let mut link = |ui: &mut Ui, title: &str, about: &str, button: &str, address| {
            setting_row(ui, title, about, |ui, _| {
                if ui.add(Button::new(button)).clicked() {
                    open = Some(address);
                }
            });
        };
        link(
            ui,
            "Based on Roblox Account Manager by ic3w0lf22",
            "",
            "Open original",
            ORIGINAL,
        );
        let title = "Licence: GPL-3.0";
        let about = "Free software, without any warranty.";
        link(ui, title, about, "Read licence", LICENCE);
        link(ui, "Source code", "", "Open repository", SOURCE);
    });
    ui.add_space(8.0);
    widgets::hint(
        ui,
        "Suigin is not made by, endorsed by or connected to Roblox.",
    );
    if let Some(address) = open {
        app.open_link(address);
    }
}

fn pc(app: &mut App, ui: &mut Ui) {
    let mut report = false;
    section(ui, "This PC", |ui| {
        let Some(pc) = &app.services.page.pc else {
            egui::Frame::new()
                .inner_margin(12)
                .show(ui, |ui| widgets::working(ui, "Reading\u{2026}"));
            return;
        };
        for (name, value) in pc.rows() {
            setting_row(ui, name, value, |_, _| {});
        }
        setting_row(ui, "Read here only. Not saved or sent.", "", |ui, _| {
            let button = Button::new("Copy").name("Copy the PC details");
            if ui.add(button).clicked() {
                ui.ctx().copy_text(pc.text());
            }
        });
    });
    section(ui, "Something wrong?", |ui| {
        let about = "A text to read, then copy or save and send yourself.";
        setting_row(ui, "Error report", about, |ui, _| {
            report = ui.add(Button::new("Error report\u{2026}")).clicked();
        });
    });
    if report {
        app.open_error_report();
    }
}

fn updates(app: &mut App, ui: &mut Ui) {
    let available = app.services.updates.is_some();
    let mut check = false;
    let mut install = false;
    let mut skip = false;
    section(ui, "Updates", |ui| {
        let whole = egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            if !available {
                widgets::text(ui, "Updates are off in this build.");
                widgets::hint(ui, "Get new versions from where you got this one.");
                return;
            }
            match &app.services.update {
                UpdateState::Idle => {}
                UpdateState::Checking => widgets::working(ui, "Looking for updates\u{2026}"),
                UpdateState::UpToDate => {
                    widgets::text(ui, "This is the newest version.");
                }
                UpdateState::Installing => {
                    widgets::working(ui, "Downloading and checking the update\u{2026}");
                }
                UpdateState::Installed => {
                    widgets::text(ui, "The update is installed. Restarting\u{2026}");
                }
                UpdateState::Failed(why) => error(ui, &Some(why.clone())),
                UpdateState::Available { version, notes } => {
                    ui.label(Type::Strong.text(format!("Suigin {version} is available.")));
                    if !notes.is_empty() {
                        egui::ScrollArea::vertical()
                            .id_salt("notes")
                            .max_height(180.0)
                            .show(ui, |ui| widgets::text(ui, notes));
                    }
                    ui.horizontal(|ui| {
                        let button = Button::new("Install and restart").primary();
                        install = ui.add(button).clicked();
                        skip = ui.add(Button::new("Skip this version")).clicked();
                    });
                }
            }
            let busy = matches!(
                app.services.update,
                UpdateState::Checking | UpdateState::Installing | UpdateState::Installed
            );
            check = ui
                .add(Button::new("Check for updates").enabled(!busy))
                .clicked();
        });
        super::search::row(ui, "Updates", "", whole.response.rect);
    });
    if check {
        app.check_for_updates(true);
    }
    if install {
        app.install_update();
    }
    if skip {
        app.skip_update();
    }
}
