//! Settings pages. Only settings that do something, or need a risk notice.

use eframe::egui::{self, RichText};
use ram_core::settings::{ApiScope, Colour, SingletonMode, Theme};
use time::OffsetDateTime;

use crate::app::{App, Page, Tab};
use crate::dialog::Risk;
use crate::theme;

use super::gate::{error, protection};
use super::settled;

const TABS: [(Tab, &str); 6] = [
    (Tab::General, "General"),
    (Tab::MultiInstance, "Multi-instance"),
    (Tab::LocalApi, "Local API"),
    (Tab::Themes, "Theme"),
    (Tab::Backups, "Backups"),
    (Tab::Password, "Password"),
];

pub(crate) fn when(at: OffsetDateTime) -> String {
    format!("{} {:02}:{:02} UTC", at.date(), at.hour(), at.minute())
}

pub(super) fn show(app: &mut App, ui: &mut egui::Ui, tab: Tab) {
    egui::Panel::left("tabs")
        .resizable(false)
        .exact_size(150.0)
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                for (each, name) in TABS {
                    if ui.selectable_label(tab == each, name).clicked() {
                        app.open_page(Page::Settings(each));
                    }
                }
            });
        });
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.set_max_width(560.0);
                match tab {
                    Tab::General => general(app, ui),
                    Tab::MultiInstance => multi_instance(app, ui),
                    Tab::LocalApi => local_api(app, ui),
                    Tab::Themes => themes(app, ui),
                    Tab::Backups => backups(app, ui),
                    Tab::Password => password(app, ui),
                }
            });
    });
    if settled(ui.ctx(), &app.dialog) {
        app.commit_settings();
    }
}

fn general(app: &mut App, ui: &mut egui::Ui) {
    let general = &mut app.editing.general;
    ui.heading("Account list");
    ui.checkbox(&mut general.show_groups, "Show groups");
    ui.checkbox(
        &mut general.hide_usernames,
        "Hide usernames, display names and user IDs",
    );
    let mut aging = general.aging_days.is_some();
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut aging, "Mark accounts not used for")
            .changed()
        {
            general.aging_days = aging.then_some(20);
        }
        let mut days = general.aging_days.unwrap_or(20);
        let field = egui::DragValue::new(&mut days)
            .range(1..=3650)
            .suffix(" days");
        if ui.add_enabled(aging, field).changed() {
            general.aging_days = Some(days);
        }
    });
    ui.add_space(10.0);
    ui.heading("Presence");
    ui.checkbox(
        &mut general.show_presence,
        "Show who is online or in a game",
    );
    ui.horizontal(|ui| {
        let label = ui.label("Check every");
        let mut seconds = general.presence_interval.as_secs();
        let field = egui::DragValue::new(&mut seconds)
            .range(30..=3600)
            .suffix(" seconds");
        if ui
            .add_enabled(general.show_presence, field)
            .labelled_by(label.id)
            .changed()
        {
            general.presence_interval = std::time::Duration::from_secs(seconds);
        }
    });
}

/// A check box that opens a notice instead of turning on directly.
fn risky(app: &mut App, ui: &mut egui::Ui, risk: Risk, on: bool, text: &str) {
    let mut wanted = on;
    if ui.checkbox(&mut wanted, text).changed() {
        app.toggle_risky(risk, wanted);
    }
}

fn multi_instance(app: &mut App, ui: &mut egui::Ui) {
    ui.heading("Multi-instance");
    ui.label("These apply to games started from this app, once it can start them.");
    ui.add_space(6.0);
    let launch = &app.editing.launch;
    let on = launch.multi_instance && launch.multi_instance_risk_accepted;
    let cookie = launch.hold_client_cookie_file;
    risky(
        app,
        ui,
        Risk::MultiInstance,
        on,
        "Allow more than one Roblox client",
    );
    ui.indent("mode", |ui| {
        ui.label("Which name to hold (tools disagree; try another if one fails)");
        ui.add_enabled_ui(on, |ui| {
            let mode = &mut app.editing.launch.singleton_mode;
            ui.radio_value(mode, SingletonMode::EventName, "Event name");
            ui.radio_value(mode, SingletonMode::MutexName, "Mutex name");
            ui.radio_value(mode, SingletonMode::Both, "Both");
        });
    });
    ui.add_space(6.0);
    risky(
        app,
        ui,
        Risk::CookieFile,
        cookie,
        "Hold the client cookie file open (against error 773)",
    );
}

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

fn local_api(app: &mut App, ui: &mut egui::Ui) {
    ui.heading("Local API");
    ui.label("Lets other programs on this PC use the app, once its server is included.");
    ui.add_space(6.0);
    let enabled = app.editing.api.enabled;
    risky(app, ui, Risk::LocalApi, enabled, "Turn on the local API");
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            let label = ui.label("Port");
            ui.add(egui::DragValue::new(&mut app.editing.api.port).range(1024..=65535))
                .labelled_by(label.id);
        });
        ui.checkbox(
            &mut app.editing.api.legacy_routes,
            "Also accept the original app's addresses (the token is still required)",
        );
        ui.add_space(6.0);
        ui.label("Permissions");
        for (scope, name) in SCOPES {
            let has = app.editing.api.scopes.contains(&scope);
            if scope == ApiScope::ReadCookies {
                risky(app, ui, Risk::ReadCookies, has, name);
                continue;
            }
            let mut wanted = has;
            if ui.checkbox(&mut wanted, name).changed() {
                let scopes = &mut app.editing.api.scopes;
                if wanted {
                    scopes.push(scope);
                } else {
                    scopes.retain(|s| *s != scope);
                }
            }
        }
    });
}

fn swatch(ui: &mut egui::Ui, name: &str, value: &mut Colour) {
    ui.label(name);
    let [_, r, g, b] = value.0.to_be_bytes();
    let mut rgb = [r, g, b];
    if ui.color_edit_button_srgb(&mut rgb).changed() {
        *value = Colour(u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]));
    }
    ui.monospace(format!("#{:06x}", value.0));
    ui.end_row();
}

fn themes(app: &mut App, ui: &mut egui::Ui) {
    ui.heading("Theme");
    ui.label("Changes show at once. Save keeps them.");
    let saved = app.settings.theme.clone();
    let mut theme = app.theme_draft.clone().unwrap_or_else(|| saved.clone());
    ui.horizontal(|ui| {
        if ui.button("Use the dark preset").clicked() {
            theme = Theme::default();
        }
        if ui.button("Use the light preset").clicked() {
            theme = theme::light();
        }
    });
    ui.checkbox(&mut theme.dark, "Dark controls");
    egui::Grid::new("colours").num_columns(3).show(ui, |ui| {
        swatch(ui, "Background", &mut theme.background);
        swatch(ui, "Fields and dialogs", &mut theme.surface);
        swatch(ui, "Text", &mut theme.text);
        swatch(ui, "Accent", &mut theme.accent);
        swatch(ui, "Borders", &mut theme.border);
    });
    let lowest = theme::contrast(theme.text, theme.background)
        .min(theme::contrast(theme.text, theme.surface));
    if lowest < 4.5 {
        let caution = theme::status(theme.dark).caution;
        ui.label(
            RichText::new(format!(
                "Text may be hard to read: contrast {lowest:.1} to 1. Aim for 4.5 or more."
            ))
            .color(caution),
        );
    }
    let changed = theme != saved;
    app.theme_draft = changed.then_some(theme);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(changed, egui::Button::new("Save theme"))
            .clicked()
        {
            app.save_theme();
        }
        if ui
            .add_enabled(changed, egui::Button::new("Undo changes"))
            .clicked()
        {
            app.theme_draft = None;
        }
    });
}

fn backups(app: &mut App, ui: &mut egui::Ui) {
    ui.heading("Backups");
    ui.label("The previous version of the account file is kept every time it is saved.");
    ui.add_space(6.0);
    let mut chosen = None;
    match &app.backups {
        None => {
            ui.spinner();
        }
        Some(backups) if backups.is_empty() => {
            ui.weak("There are no backups yet.");
        }
        Some(backups) => {
            egui::Grid::new("backups")
                .num_columns(3)
                .striped(true)
                .show(ui, |ui| {
                    for backup in backups {
                        ui.label(when(backup.taken_at));
                        ui.label(format!("{} KB", backup.bytes.div_ceil(1024)));
                        if ui.button("Restore\u{2026}").clicked() {
                            chosen = Some(backup.clone());
                        }
                        ui.end_row();
                    }
                });
        }
    }
    if let Some(backup) = chosen {
        app.ask_restore(backup);
    }
}

fn password(app: &mut App, ui: &mut egui::Ui) {
    ui.heading("Change how the account file is protected");
    ui.label("Backups made before the change keep their old protection.");
    ui.add_space(6.0);
    let entered = protection(ui, &mut app.new_key);
    ui.add_space(6.0);
    error(ui, &app.new_key.error);
    let busy = app.new_key.busy;
    if ui.add_enabled(!busy, egui::Button::new("Change")).clicked() || entered {
        app.change_password();
    }
}
