//! First run and unlocking.

use eframe::egui::{
    self, Align2, Key, Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, vec2,
};
use ram_core::traits::Backup;

use crate::app::{App, Damaged, Phase};
use crate::dialog::Gate;
use crate::icons::Icon;
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Tone, Width};

use super::forget;
use super::settings::search;

const WIDTH: f32 = 380.0;

/// A labelled, masked field. True when Enter was pressed in it.
pub(super) fn password(ui: &mut Ui, name: &str, text: &mut String) -> bool {
    let field = secret_field(ui, name, text);
    entered(ui, &field)
}

fn entered(ui: &Ui, field: &egui::Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn secret_field(ui: &mut Ui, name: &str, text: &mut String) -> egui::Response {
    let edit = egui::TextEdit::singleline(text)
        .id_salt(name)
        .password(true)
        .desired_width(f32::INFINITY);
    let response = widgets::labelled(ui, name, edit);
    if text.is_empty() {
        forget(ui.ctx(), response.id);
    }
    response
}

pub(super) fn error(ui: &mut Ui, why: &Option<ram_core::Explanation>) {
    if let Some(why) = why {
        widgets::remark(ui, Icon::Error, Tone::Error, &why.message);
        widgets::hint(ui, &why.next_step);
    }
}

/// A radio button drawn as a card with a title and what it means.
fn option(ui: &mut Ui, on: bool, title: &str, about: &str) -> bool {
    let p = widgets::palette(ui);
    let width = ui.available_width();
    let text = ui
        .painter()
        .layout(about.to_owned(), Type::Body.font(), p.text3, width - 50.0);
    let size = vec2(width, 40.0 + text.size().y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, title));
    let edge = if on { p.text } else { p.border };
    ui.painter().rect(
        rect,
        theme::RADIUS_CARD,
        p.surface,
        Stroke::new(1.0, edge),
        StrokeKind::Inside,
    );
    widgets::focus_ring(ui, &response, theme::RADIUS_CARD);
    search::row(ui, title, about, rect);
    let mark = rect.left_top() + vec2(19.0, 19.0);
    ui.painter()
        .circle_stroke(mark, 6.5, Stroke::new(1.0, edge));
    if on {
        ui.painter().circle_filled(mark, 3.5, p.text);
    }
    widgets::line(
        ui.painter(),
        rect.left_top() + vec2(36.0, 19.0),
        Align2::LEFT_CENTER,
        width - 50.0,
        title,
        Type::Strong,
        p.text,
    );
    ui.painter()
        .galley(rect.left_top() + vec2(36.0, 30.0), text, p.text3);
    response.clicked()
}

/// The two ways to protect the file. True when Enter was pressed in a field.
pub(super) fn protection(ui: &mut Ui, gate: &mut Gate) -> bool {
    let windows = "Windows sign-in";
    let about = "Opens without asking, only for your Windows user on this PC.";
    if option(ui, !gate.use_password, windows, about) {
        gate.use_password = false;
    }
    let about = "Asked for each time. The file can move to another PC.";
    if option(ui, gate.use_password, "A password", about) {
        gate.use_password = true;
    }
    let mut entered = false;
    if gate.use_password {
        ui.columns(2, |columns| {
            entered = password(&mut columns[0], "Password", &mut gate.password.0);
            entered |= password(&mut columns[1], "Password again", &mut gate.confirm.0);
        });
        widgets::hint(ui, "A lost password can't be recovered.");
    }
    entered
}

/// What was asked for on the damaged-file screen.
enum Ask {
    Recover(String),
    StartFresh,
}

/// The saved copies, each with a button that brings it back.
fn damaged(ui: &mut Ui, screen: &mut Damaged, backups: Option<&[Backup]>) -> Option<Ask> {
    let Some(backups) = backups else {
        widgets::working(ui, "Looking for saved copies\u{2026}");
        return None;
    };
    let mut ask = None;
    if screen.unlisted.is_some() {
        widgets::text(
            ui,
            "The saved copies could not be listed, but there may be some. Check again before \
             you start a new file.",
        );
        error(ui, &screen.unlisted);
    } else if backups.is_empty() {
        widgets::hint(ui, "There is no saved copy.");
    } else {
        password(ui, "Password, if the copy has one", &mut screen.password.0);
        saved_copies(ui, screen.busy, backups, &mut ask);
        widgets::hint(
            ui,
            "Restoring keeps the present file in the folder under another name.",
        );
    }
    error(ui, &screen.error);
    if screen.confirm_fresh {
        widgets::text(
            ui,
            "A new file starts with no accounts. The old file and its backups stay in the \
             folder under other names.",
        );
        ui.horizontal(|ui| {
            if ui
                .add(Button::new("Start with no accounts").danger())
                .clicked()
            {
                ask = Some(Ask::StartFresh);
            }
            screen.confirm_fresh = !ui.add(Button::new("Cancel")).clicked();
        });
    } else {
        let button = Button::new("Start a new account file\u{2026}").enabled(!screen.busy);
        screen.confirm_fresh = ui.add(button).clicked();
    }
    ask
}

fn saved_copies(ui: &mut Ui, busy: bool, backups: &[Backup], ask: &mut Option<Ask>) {
    let columns = [Width::Share(1.0), Width::Fixed(70.0), Width::Fixed(90.0)];
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        widgets::table_header(
            ui,
            &[
                ("Backup", columns[0], false),
                ("Size", columns[1], false),
                ("", columns[2], false),
            ],
        );
        egui::ScrollArea::vertical()
            .id_salt("damaged backups")
            .max_height(140.0)
            .show(ui, |ui| {
                let p = widgets::palette(ui);
                for backup in backups {
                    let size = vec2(ui.available_width(), theme::ACCOUNT_ROW);
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    widgets::row_back(ui, rect, false, false);
                    let cells = widgets::columns(rect, &columns);
                    let taken = super::settings::when(backup.taken_at);
                    let words = [taken.clone(), format!("{} KB", backup.bytes.div_ceil(1024))];
                    for (cell, words) in cells.iter().zip(&words) {
                        widgets::line(
                            ui.painter(),
                            cell.left_center(),
                            Align2::LEFT_CENTER,
                            cell.width(),
                            words,
                            Type::Body,
                            p.text,
                        );
                    }
                    let name = format!("Restore the copy from {taken}");
                    let button = Button::new("Restore").name(&name).enabled(!busy);
                    let response = ui.put(cells[2], button);
                    if response.gained_focus() {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() {
                        *ask = Some(Ask::Recover(backup.name.clone()));
                    }
                }
            });
    });
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let mut submit = false;
    let mut retry = false;
    let mut import = false;
    let mut ask = None;
    let mut use_copy = None;
    egui::CentralPanel::default().show(ui, |ui| {
        // The damaged-file screen is taller than the smallest window.
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space((ui.available_height() * 0.18).min(110.0));
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(WIDTH, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        let title = |ui: &mut Ui, words: &str| {
                            ui.add(egui::Label::new(Type::FirstRun.text(words)).wrap());
                        };
                        match &mut app.phase {
                            Phase::Checking => {
                                widgets::working(ui, "Looking for your account file\u{2026}");
                            }
                            Phase::CheckFailed { why, unreadable } => {
                                title(ui, "The account file could not be checked");
                                error(ui, &Some(why.clone()));
                                retry = ui.add(Button::new("Try again").primary()).clicked();
                                if *unreadable && ui.add(Button::new("Use a saved copy")).clicked()
                                {
                                    use_copy = Some(why.clone());
                                }
                            }
                            Phase::Create(gate) => {
                                title(ui, "Choose how to protect your accounts");
                                widgets::hint(
                                    ui,
                                    "Suigin keeps your accounts in one encrypted file on this PC.",
                                );
                                submit |= protection(ui, gate);
                                error(ui, &gate.error);
                                let go = Button::new("Continue")
                                    .primary()
                                    .width(WIDTH)
                                    .busy(gate.busy);
                                submit |= ui.add(go).clicked();
                                widgets::rule(ui);
                                ui.horizontal(|ui| {
                                    widgets::hint(ui, "Coming from Roblox Account Manager?");
                                    let button = Button::new("Import accounts")
                                        .icon(Icon::Folder)
                                        .enabled(!gate.busy);
                                    ui.add_space(
                                        (ui.available_width() - button.size(ui).x).max(0.0),
                                    );
                                    import = ui.add(button).clicked();
                                });
                            }
                            Phase::Unlock(gate) => {
                                title(ui, "Unlock your accounts");
                                // Busy without a password means Windows is opening it.
                                if gate.busy && gate.password.0.is_empty() && !gate.focused {
                                    widgets::working(ui, "Opening\u{2026}");
                                    return;
                                }
                                let field = secret_field(ui, "Password", &mut gate.password.0);
                                submit |= entered(ui, &field);
                                if gate.wrong_password {
                                    let red = widgets::palette(ui).error;
                                    ui.painter().rect_stroke(
                                        field.rect,
                                        theme::RADIUS_CONTROL,
                                        Stroke::new(1.0, red),
                                        StrokeKind::Inside,
                                    );
                                }
                                if !std::mem::replace(&mut gate.focused, true) {
                                    field.request_focus();
                                }
                                error(ui, &gate.error);
                                let go =
                                    Button::new("Unlock").primary().width(WIDTH).busy(gate.busy);
                                submit |= ui.add(go).clicked();
                                if gate.error.is_some() {
                                    retry = ui.add(Button::new("Check the file again")).clicked();
                                }
                                if let Some(why) = &gate.error
                                    && ui.add(Button::new("Use a saved copy")).clicked()
                                {
                                    use_copy = Some(why.clone());
                                }
                            }
                            Phase::Damaged(screen) => {
                                title(
                                    ui,
                                    if screen.asked {
                                        "Go back to a saved copy"
                                    } else {
                                        "Your account file is damaged"
                                    },
                                );
                                widgets::hint(ui, "The app has not changed it.");
                                error(ui, &Some(screen.why.clone()));
                                ask = damaged(ui, screen, app.backups.as_deref());
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(Button::new("Show folder").icon(Icon::Folder))
                                        .clicked()
                                    {
                                        (app.platform.show_folder)();
                                    }
                                    retry = ui.add(Button::new("Check again").primary()).clicked();
                                });
                            }
                            Phase::Open => {}
                        }
                    },
                );
            });
        });
    });
    if import {
        app.import_next = true;
        submit = true;
    }
    if submit {
        app.submit_gate();
    }
    if retry {
        app.check_vault();
    }
    if let Some(why) = use_copy {
        app.damaged(why);
        if let Phase::Damaged(screen) = &mut app.phase {
            screen.asked = true;
        }
    }
    match ask {
        Some(Ask::Recover(name)) => app.recover(name),
        Some(Ask::StartFresh) => app.start_fresh(),
        None => {}
    }
}

#[cfg(test)]
mod tests;
