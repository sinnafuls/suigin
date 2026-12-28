//! Sending error reports to an address of the user's. Off until accepted.

use std::sync::Arc;

use eframe::egui::{self, Key, Ui};
use ram_core::SecretString;

use super::risky;
use crate::app::App;
use crate::dialog::{Risk, SecretInput};
use crate::view::forget;
use crate::widgets::{self, Button, section};

/// The secrets being typed. Saved ones are never shown.
#[derive(Default)]
pub(crate) struct Typed {
    address: SecretInput,
    token: SecretInput,
}

#[derive(Clone, Copy)]
enum Field {
    Address,
    Token,
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let on = app.editing.reports.on();
    let (address, token) = app.engine.has_report_secrets().unwrap_or_default();
    section(ui, "Send error reports", |ui| {
        let about = match (on, address) {
            (false, _) => "Off. Nothing is sent.",
            (true, false) => "On, but nothing is sent until an address is saved.",
            (true, true) => "On. Reports leave this PC.",
        };
        let title = "Send reports by itself";
        risky(app, ui, Risk::Reports, on, title, about);
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            secret(app, ui, Field::Address, "Report address (https)", address);
            secret(app, ui, Field::Token, "Report token (optional)", token);
        });
    });
}

fn secret(app: &mut App, ui: &mut Ui, which: Field, name: &str, saved: bool) {
    let typed = &mut app.services.page.reports;
    let input = match which {
        Field::Address => &mut typed.address,
        Field::Token => &mut typed.token,
    };
    let id = ui.make_persistent_id(name);
    let edit = egui::TextEdit::singleline(&mut input.0)
        .id(id)
        .password(true)
        .hint_text(if saved { "Saved" } else { "Not set" })
        // Less the margins of the field.
        .desired_width(ui.available_width() - 18.0);
    let field = widgets::labelled(ui, name, edit);
    let value = input.0.trim();
    let usable = match which {
        Field::Address => value.starts_with("https://"),
        Field::Token => !value.is_empty(),
    };
    if value.is_empty() && !field.has_focus() {
        // Undo would bring a cleared value back.
        forget(ui.ctx(), id);
    }
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let (save, remove) = ui
        .horizontal(|ui| {
            let words = format!("Save: {name}");
            let button = Button::new("Save").name(&words).enabled(usable);
            let save = ui.add(button).clicked();
            let words = format!("Remove: {name}");
            let button = Button::new("Remove").name(&words).enabled(saved);
            (save, ui.add(button).clicked())
        })
        .inner;
    let new = if usable && (save || entered) {
        let new = SecretString::from(value);
        input.clear();
        Some(new)
    } else if remove {
        None
    } else {
        return;
    };
    let engine = Arc::clone(&app.engine);
    app.change(async move {
        match which {
            Field::Address => engine.set_report_address(new).await,
            Field::Token => engine.set_report_token(new).await,
        }
    });
}
