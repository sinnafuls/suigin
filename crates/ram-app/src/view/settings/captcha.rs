//! Answering Roblox's launch checks. Everything here is off until accepted.

use std::sync::Arc;

use eframe::egui::{self, Key, Ui};
use ram_core::SecretString;
use ram_engine::CaptchaSecret;

use super::{flag, number, risky};
use crate::app::App;
use crate::dialog::{Risk, SecretInput};
use crate::view::forget;
use crate::widgets::{self, Button, section, setting_row};

/// The secrets being typed. Saved ones are never shown.
#[derive(Default)]
pub(crate) struct Typed {
    address: SecretInput,
    token: SecretInput,
    report: SecretInput,
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let on = app.editing.captcha.on();
    section(ui, "Security checks", |ui| {
        let about = if on {
            "On. A launch that meets a check tries to answer it."
        } else {
            "Off. A launch that meets a check stops and asks you."
        };
        let title = "Answer checks by itself";
        risky(app, ui, Risk::Captcha, on, title, about);
        ui.add_enabled_ui(on, |ui| {
            let how = &mut app.editing.captcha;
            flag(
                ui,
                "Solve proof-of-work puzzles",
                "On this PC. Takes some seconds of one processor core.",
                &mut how.solve_pow,
            );
            flag(
                ui,
                "Ask your solver about captchas",
                "Needs the third-party solver below.",
                &mut how.solve_captcha,
            );
            setting_row(ui, "Checks to answer per launch", "", |ui, label| {
                number(ui, label, &mut how.max_calls, 1..=5, "");
            });
        });
    });
    widgets::hint(
        ui,
        "A check that is not answered marks the account, stops its schedule and offers its \
         browser, where you complete it yourself. None of this is confirmed on live Roblox.",
    );
    let sends = app.editing.captcha.third_party_on();
    section(ui, "Third-party solver", |ui| {
        let about = "Sends the account's full cookie to the operator of the address. Only https \
                     addresses on the internet are used.";
        ui.add_enabled_ui(on, |ui| {
            risky(
                app,
                ui,
                Risk::Solver,
                sends,
                "Use a third-party solver",
                about,
            );
        });
    });
    section(ui, "Solver and reports", |ui| {
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            secret(app, ui, CaptchaSecret::SolverAddress, "Solver address");
            secret(
                app,
                ui,
                CaptchaSecret::SolverToken,
                "Solver token (optional)",
            );
            secret(
                app,
                ui,
                CaptchaSecret::ReportAddress,
                "Status report address (optional)",
            );
        });
    });
    widgets::hint(
        ui,
        "While answering is on, the report address is sent the username, what happened and the \
         time. Never a cookie.",
    );
}

/// A value that is written, never shown.
fn secret(app: &mut App, ui: &mut Ui, which: CaptchaSecret, name: &str) {
    let saved = app.engine.has_captcha_secret(which).unwrap_or(false);
    let typed = &mut app.services.page.captcha;
    let input = match which {
        CaptchaSecret::SolverAddress => &mut typed.address,
        CaptchaSecret::SolverToken => &mut typed.token,
        CaptchaSecret::ReportAddress => &mut typed.report,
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
    let usable = if which == CaptchaSecret::SolverToken {
        !value.is_empty()
    } else {
        value.starts_with("https://")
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
    app.change(async move { engine.set_captcha_secret(which, new).await });
}
