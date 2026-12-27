//! First run and unlocking.

use eframe::egui::{self, Key};

use crate::app::{App, Phase};
use crate::dialog::Gate;
use crate::theme;

use super::forget;

/// A labelled, masked field. True when Enter was pressed in it.
pub(super) fn password(ui: &mut egui::Ui, name: &str, text: &mut String) -> bool {
    let field = secret_field(ui, name, text);
    entered(ui, &field)
}

fn entered(ui: &egui::Ui, field: &egui::Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn secret_field(ui: &mut egui::Ui, name: &str, text: &mut String) -> egui::Response {
    let label = ui.label(name);
    let response = ui
        .add(
            egui::TextEdit::singleline(text)
                .id_salt(name)
                .password(true)
                .desired_width(280.0),
        )
        .labelled_by(label.id);
    if text.is_empty() {
        forget(ui.ctx(), response.id);
    }
    response
}

pub(super) fn error(ui: &mut egui::Ui, why: &Option<ram_core::Explanation>) {
    if let Some(why) = why {
        let bad = theme::status(ui.visuals().dark_mode).bad;
        ui.colored_label(bad, &why.message);
        ui.label(&why.next_step);
    }
}

/// The two ways to protect the file.
pub(super) fn protection(ui: &mut egui::Ui, gate: &mut Gate) -> bool {
    ui.radio_value(&mut gate.use_password, false, "Protect with Windows");
    ui.indent("windows", |ui| {
        ui.weak("Opens without a password, only for your Windows user on this PC.");
    });
    ui.radio_value(&mut gate.use_password, true, "Protect with a password");
    ui.indent("password", |ui| {
        ui.weak("Can be moved to another PC. A forgotten password cannot be recovered.");
    });
    let mut entered = false;
    if gate.use_password {
        ui.add_space(4.0);
        password(ui, "New password", &mut gate.password.0);
        entered = password(ui, "Repeat the password", &mut gate.confirm.0);
    }
    entered
}

pub(super) fn show(app: &mut App, ui: &mut egui::Ui) {
    let mut submit = false;
    let mut retry = false;
    egui::CentralPanel::default().show(ui, |ui| {
        ui.add_space((ui.available_height() * 0.2).min(120.0));
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(380.0, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| match &mut app.phase {
                    Phase::Checking => {
                        ui.spinner();
                        ui.label("Looking for your account file\u{2026}");
                    }
                    Phase::CheckFailed(why) => {
                        ui.heading("The account file could not be checked");
                        error(ui, &Some(why.clone()));
                        retry = ui.button("Try again").clicked();
                    }
                    Phase::Create(gate) => {
                        ui.heading("Set up your account file");
                        ui.label("Your accounts are kept in one encrypted file on this PC.");
                        ui.add_space(8.0);
                        submit |= protection(ui, gate);
                        ui.add_space(8.0);
                        error(ui, &gate.error);
                        ui.add_enabled_ui(!gate.busy, |ui| {
                            submit |= ui.button("Create").clicked();
                        });
                    }
                    Phase::Unlock(gate) => {
                        ui.heading("Unlock your accounts");
                        // Busy without a password means Windows is opening it.
                        if gate.busy {
                            ui.spinner();
                            return;
                        }
                        let field = secret_field(ui, "Password", &mut gate.password.0);
                        submit |= entered(ui, &field);
                        if !std::mem::replace(&mut gate.focused, true) {
                            field.request_focus();
                        }
                        ui.add_space(8.0);
                        error(ui, &gate.error);
                        submit |= ui.button("Unlock").clicked();
                        if gate.error.is_some() {
                            retry = ui.button("Check the file again").clicked();
                        }
                    }
                    Phase::Open => {}
                },
            );
        });
    });
    if submit {
        app.submit_gate();
    }
    if retry {
        app.check_vault();
    }
}
