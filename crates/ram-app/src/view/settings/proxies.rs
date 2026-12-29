//! Proxies for session checks. Saved lists and keys are never shown again.

use std::sync::Arc;

use eframe::egui::{self, Key, Ui, WidgetInfo, accesskit::Role};
use ram_core::proxy::parse_list;
use ram_core::settings::{ProxyMode, ProxySettings, ProxySource};

use super::{flag, risky};
use crate::app::App;
use crate::dialog::{Risk, SecretInput};
use crate::view::forget;
use crate::widgets::{self, Button, section, setting_row};

/// What is being typed. Saved values are never shown.
#[derive(Default)]
pub(crate) struct Typed {
    list: SecretInput,
    key: SecretInput,
}

const SOURCES: [(ProxySource, &str, &str); 2] = [
    (
        ProxySource::List,
        "My list",
        "A list of proxy addresses you paste.",
    ),
    (
        ProxySource::WebShare,
        "WebShare residential",
        "One exit per account, from your WebShare plan.",
    ),
];

const MODES: [(ProxyMode, &str, &str); 3] = [
    (
        ProxyMode::RoundRobin,
        "In turn",
        "Each check takes the next proxy.",
    ),
    (ProxyMode::Random, "At random", "Each check picks one."),
    (
        ProxyMode::Sticky,
        "One per account",
        "An account keeps its proxy while Suigin runs.",
    ),
];

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let on = app.editing.proxies.on();
    let source = app.editing.proxies.source;
    let saved = app.engine.proxy_count().unwrap_or(0);
    let has_key = app.engine.has_webshare_key().unwrap_or(false);
    section(ui, "Session checks", |ui| {
        let about = match (on, source, saved, has_key) {
            (false, _, _, _) => "Off. Session checks go to Roblox directly.",
            (true, ProxySource::List, 0, _) => "On, but the list is empty, so checks go directly.",
            (true, ProxySource::List, _, _) => "On. Session checks go through your proxies.",
            (true, ProxySource::WebShare, _, false) => {
                "On, but no WebShare key is saved, so checks go directly."
            }
            (true, ProxySource::WebShare, _, true) => {
                "On. Each account is checked through its own WebShare exit."
            }
        };
        let title = "Check sessions through proxies";
        risky(app, ui, Risk::Proxies, on, title, about);
        ui.add_enabled_ui(on, |ui| {
            flag(
                ui,
                "Go directly when no proxy works",
                "Otherwise the check fails. Roblox then sees your own address.",
                &mut app.editing.proxies.allow_direct_fallback,
            );
        });
    });
    section(ui, "Where the proxies come from", |ui| {
        for (value, name, about) in SOURCES {
            setting_row(ui, name, about, |ui, _| {
                let source = &mut app.editing.proxies.source;
                widgets::radio(ui, source, value, "").widget_info(|| {
                    WidgetInfo::selected(Role::RadioButton, true, *source == value, name)
                });
            });
        }
    });
    match source {
        ProxySource::List => {
            section(ui, "Which proxy", |ui| {
                for (value, name, about) in MODES {
                    setting_row(ui, name, about, |ui, _| {
                        ui.add_enabled_ui(on, |ui| {
                            let mode = &mut app.editing.proxies.mode;
                            widgets::radio(ui, mode, value, "").widget_info(|| {
                                WidgetInfo::selected(Role::RadioButton, on, *mode == value, name)
                            });
                        });
                    });
                }
            });
            section(ui, "List", |ui| {
                egui::Frame::new().inner_margin(12).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    list(app, ui, saved);
                });
            });
        }
        ProxySource::WebShare => webshare(app, ui, has_key, on),
    }
    widgets::hint(
        ui,
        "Only session checks use them. Launches, the browser, webhooks and everything else \
         do not.",
    );
}

fn webshare(app: &mut App, ui: &mut Ui, has_key: bool, on: bool) {
    section(ui, "WebShare residential", |ui| {
        let country = &mut app.editing.proxies.webshare_country;
        let about = if ProxySettings::usable_country(country) {
            "Two-letter exit country, for example us. Empty lets WebShare choose (us)."
        } else {
            "Not used: write two letters, for example us, or leave it empty."
        };
        setting_row(ui, "Exit country", about, |ui, label| {
            ui.add_enabled_ui(on, |ui| {
                let edit = egui::TextEdit::singleline(country).desired_width(60.0);
                widgets::field(ui, edit).labelled_by(label);
            });
        });
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            key(app, ui, has_key);
        });
    });
    widgets::hint(
        ui,
        "The WebShare API key is kept encrypted with your accounts and never shown again. Each \
         account gets its own exit address with a session number that is never reused. A new \
         exit may prompt a security check.",
    );
}

fn key(app: &mut App, ui: &mut Ui, saved: bool) {
    let typed = &mut app.services.page.proxies.key;
    let name = "WebShare API key";
    let id = ui.make_persistent_id(name);
    let edit = egui::TextEdit::singleline(&mut typed.0)
        .id(id)
        .password(true)
        .hint_text(if saved { "Saved" } else { "Not set" })
        // Less the margins of the field.
        .desired_width(ui.available_width() - 18.0);
    let field = widgets::labelled(ui, name, edit);
    let value = typed.0.trim();
    let usable =
        !value.is_empty() && value.len() <= 256 && value.bytes().all(|b| b.is_ascii_graphic());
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
        let new = ram_core::SecretString::from(value);
        typed.clear();
        Some(new)
    } else if remove {
        None
    } else {
        return;
    };
    let engine = Arc::clone(&app.engine);
    app.change(async move { engine.set_webshare_key(new).await });
}

fn list(app: &mut App, ui: &mut Ui, saved: usize) {
    let typed = &mut app.services.page.proxies.list;
    let kept = match saved {
        0 => "No proxies saved.".to_owned(),
        1 => "1 proxy saved.".to_owned(),
        more => format!("{more} proxies saved."),
    };
    widgets::hint(ui, &kept);
    let id = ui.make_persistent_id("proxy-list");
    let edit = egui::TextEdit::multiline(&mut typed.0)
        .id(id)
        .hint_text("host:port or socks5://user:password@host:port, one per line")
        .desired_rows(4)
        // Less the margins of the field.
        .desired_width(ui.available_width() - 18.0);
    let field = widgets::labelled(ui, "New list", edit);
    if typed.0.is_empty() && !field.has_focus() {
        // Undo would bring a cleared list back.
        forget(ui.ctx(), id);
    }
    let parsed = parse_list(&typed.0);
    let usable = parsed.as_ref().is_ok_and(|list| !list.is_empty());
    if let Err(line) = parsed {
        let words = format!("Line {line} cannot be used.");
        widgets::hint(ui, &words);
    }
    let (save, remove) = ui
        .horizontal(|ui| {
            let button = Button::new("Save").name("Save the proxy list");
            let save = ui.add(button.enabled(usable)).clicked();
            let button = Button::new("Remove").name("Remove the proxy list");
            (save, ui.add(button.enabled(saved > 0)).clicked())
        })
        .inner;
    let new = if save {
        let new = typed.take();
        Some(new)
    } else if remove {
        None
    } else {
        return;
    };
    let engine = Arc::clone(&app.engine);
    app.change(async move { engine.set_proxies(new).await });
}
