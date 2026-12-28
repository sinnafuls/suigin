//! Proxies for session checks. The saved list is never shown again.

use std::sync::Arc;

use eframe::egui::{self, Ui, WidgetInfo, accesskit::Role};
use ram_core::proxy::parse_list;
use ram_core::settings::ProxyMode;

use super::{flag, risky};
use crate::app::App;
use crate::dialog::{Risk, SecretInput};
use crate::view::forget;
use crate::widgets::{self, Button, section, setting_row};

/// The list being pasted.
#[derive(Default)]
pub(crate) struct Typed {
    list: SecretInput,
}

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
    let saved = app.engine.proxy_count().unwrap_or(0);
    section(ui, "Session checks", |ui| {
        let about = match (on, saved) {
            (false, _) => "Off. Session checks go to Roblox directly.",
            (true, 0) => "On, but the list is empty, so checks go directly.",
            (true, _) => "On. Session checks go through your proxies.",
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
    widgets::hint(
        ui,
        "Only session checks use them. Launches, the browser, webhooks and everything else \
         do not.",
    );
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
