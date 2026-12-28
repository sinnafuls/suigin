//! The local API: whether it runs, its token, what it may do and who read
//! cookies through it.

use eframe::egui::{self, FontId, Sense, Ui};
use ram_core::settings::ApiScope;

use super::{error, risky, when};
use crate::app::App;
use crate::dialog::Risk;
use crate::icons::Icon;
use crate::services::{ApiStatus, CookieRead};
use crate::widgets::{self, Button, Tone, section, setting_row, switch};

const SCOPES: [(ApiScope, &str); 6] = [
    (ApiScope::ReadAccounts, "List accounts"),
    (ApiScope::EditAccounts, "Change account details"),
    (ApiScope::Launch, "Start games"),
    (
        ApiScope::AccountActions,
        "Act on accounts, such as blocking users",
    ),
    (ApiScope::ImportAccounts, "Add accounts"),
    (ApiScope::ReadCookies, "Read cookies (full sign-ins)"),
];

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    widgets::hint(ui, "Lets other programs on this PC use the app.");
    let enabled = app.editing.api.enabled;
    section(ui, "Connection", |ui| {
        let title = "Let other programs control this app";
        let about = if enabled {
            "On."
        } else {
            "Off. Only programs on this PC could connect."
        };
        risky(app, ui, Risk::LocalApi, enabled, title, about);
        setting_row(ui, "Port", "", |ui, label| {
            let field = egui::DragValue::new(&mut app.editing.api.port).range(1024..=65535);
            ui.add_enabled(enabled, field).labelled_by(label);
        });
        let title = "Also accept the original app's addresses";
        setting_row(ui, title, "The token is still required.", |ui, _| {
            ui.add_enabled_ui(enabled, |ui| {
                switch(ui, &mut app.editing.api.legacy_routes, title);
            });
        });
    });
    status(app, ui);
    if app.services.page.has_token {
        token(app, ui);
    }
    section(ui, "What programs may do", |ui| {
        for (scope, name) in SCOPES {
            let has = app.editing.api.scopes.contains(&scope);
            setting_row(ui, name, "", |ui, _| {
                ui.add_enabled_ui(enabled, |ui| {
                    let mut wanted = has;
                    if !switch(ui, &mut wanted, name).changed() {
                        return;
                    }
                    if scope == ApiScope::ReadCookies {
                        app.toggle_risky(Risk::ReadCookies, wanted);
                    } else if wanted {
                        app.editing.api.scopes.push(scope);
                    } else {
                        app.editing.api.scopes.retain(|s| *s != scope);
                    }
                });
            });
        }
    });
    let reads = app.services.page.cookie_reads.as_deref();
    cookie_log(app, ui, "Cookie access log", reads);
}

fn status(app: &mut App, ui: &mut Ui) {
    match &app.services.api_status {
        ApiStatus::Off => {}
        ApiStatus::Listening(address) => {
            ui.add_space(8.0);
            let words = format!("Listening on {address}.");
            widgets::remark(ui, Icon::OkCircle, Tone::Success, &words);
        }
        ApiStatus::Failed(why) => {
            ui.add_space(8.0);
            error(ui, &Some(why.clone()));
            if ui.add(Button::new("Try again")).clicked() {
                app.retry_api();
            }
        }
    }
}

fn token(app: &mut App, ui: &mut Ui) {
    let shown = app.services.page.token.is_some();
    section(ui, "Access token", |ui| {
        let about = "Programs must send this with every request.";
        setting_row(ui, "Token", about, |ui, _| {
            let words = if shown { "Hide" } else { "Show" };
            let name = format!("{words} the token");
            if ui.add(Button::new(words).name(&name)).clicked() {
                app.show_token(!shown);
            }
            if ui.add(Button::new("Copy").name("Copy the token")).clicked() {
                app.copy_token();
            }
            if ui.add(Button::new("New token")).clicked() {
                app.new_token();
            }
        });
        if let Some(token) = &app.services.page.token {
            // Painted rather than a label, which screen readers and other
            // programs could read.
            let colour = widgets::palette(ui).text2;
            let room = ui.available_width() - 24.0;
            let galley = ui.painter().layout(
                token.expose().to_owned(),
                FontId::monospace(12.0),
                colour,
                room,
            );
            let size = egui::vec2(ui.available_width(), galley.size().y + 12.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter()
                .galley(rect.min + egui::vec2(12.0, 4.0), galley, colour);
        }
    });
}

pub(super) fn cookie_log(app: &App, ui: &mut Ui, title: &str, reads: Option<&[CookieRead]>) {
    section(ui, title, |ui| {
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            match reads {
                None => widgets::working(ui, "Reading the log\u{2026}"),
                Some([]) => {
                    widgets::hint(ui, "Nothing has asked for a cookie.");
                }
                Some(reads) => {
                    for read in reads {
                        let account = read
                            .account
                            .map_or_else(|| "no known account".to_owned(), |id| app.name_of(id));
                        let at = when(read.at);
                        widgets::text(ui, &format!("{at}  {account}: {}", read.outcome));
                    }
                }
            }
        });
    });
}
