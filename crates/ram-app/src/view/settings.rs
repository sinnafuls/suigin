//! Settings pages. Only settings that do something, or need a risk notice.

use eframe::egui::{self, Sense, Ui, WidgetInfo, accesskit::Role, vec2};
use ram_core::settings::{ApiScope, Colour, SingletonMode};
use time::OffsetDateTime;

use crate::app::{App, Tab};
use crate::dialog::Risk;
use crate::icons::Icon;
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Tone, Width, section, setting_row, switch};

use super::gate::{error, protection};
use super::{PageDef, settled};

pub(super) const PAGE: PageDef = PageDef {
    title: "Settings",
    icon: Icon::Settings,
    foot: true,
    count: |_| None,
    actions: |_, _| {},
    keys: |_, _| {},
    show,
};

pub(crate) fn when(at: OffsetDateTime) -> String {
    format!("{} {:02}:{:02} UTC", at.date(), at.hour(), at.minute())
}

fn show(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    let width = if app.narrow { 140.0 } else { 168.0 };
    let tab = app.settings_tab;
    egui::Panel::left("tabs")
        .resizable(false)
        .exact_size(width)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.background).inner_margin(8))
        .show(ui, |ui| {
            let edge = ui.clip_rect();
            ui.painter()
                .vline(edge.right() - 0.5, edge.y_range(), (1.0, p.border));
            ui.spacing_mut().item_spacing.y = 2.0;
            for (each, name) in Tab::ALL {
                let size = vec2(ui.available_width(), theme::CONTROL);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let on = tab == each;
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
                if on || response.hovered() {
                    let fill = if on { p.selected } else { p.hover };
                    ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
                }
                widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
                widgets::line(
                    ui.painter(),
                    rect.left_center() + vec2(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    rect.width() - 14.0,
                    name,
                    if on { Type::Strong } else { Type::Body },
                    if on { p.text } else { p.text2 },
                );
                if response.clicked() {
                    app.open_settings(each);
                }
            }
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(tab as u8)
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(24, 16))
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(640.0));
                            let name = Tab::ALL
                                .iter()
                                .find(|(each, _)| *each == tab)
                                .map_or("", |t| t.1);
                            ui.label(Type::Dialog.text(name));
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
        });
    if settled(ui.ctx(), &app.dialog) {
        app.commit_settings();
    }
}

fn general(app: &mut App, ui: &mut Ui) {
    let general = &mut app.editing.general;
    section(ui, "Account list", |ui| {
        setting_row(ui, "Show groups", "", |ui, _| {
            switch(ui, &mut general.show_groups, "Show groups");
        });
        let name = "Hide usernames, display names and user IDs";
        setting_row(ui, name, "For streams and screenshots.", |ui, _| {
            switch(ui, &mut general.hide_usernames, name);
        });
        let name = "Mark accounts not used for a while";
        let mut aging = general.aging_days.is_some();
        setting_row(ui, name, "A clock beside the last use.", |ui, _| {
            let mut days = general.aging_days.unwrap_or(20);
            let field = egui::DragValue::new(&mut days)
                .range(1..=3650)
                .suffix(" days");
            if ui.add_enabled(aging, field).changed() {
                general.aging_days = Some(days);
            }
            if switch(ui, &mut aging, name).changed() {
                general.aging_days = aging.then_some(20);
            }
        });
    });
    section(ui, "Presence", |ui| {
        let name = "Show who is online or in a game";
        setting_row(ui, name, "", |ui, _| {
            switch(ui, &mut general.show_presence, name);
        });
        setting_row(ui, "Check every", "", |ui, label| {
            let mut seconds = general.presence_interval.as_secs();
            let field = egui::DragValue::new(&mut seconds)
                .range(30..=3600)
                .suffix(" seconds");
            if ui
                .add_enabled(general.show_presence, field)
                .labelled_by(label)
                .changed()
            {
                general.presence_interval = std::time::Duration::from_secs(seconds);
            }
        });
    });
}

/// A setting that opens a notice instead of turning on directly.
fn risky(app: &mut App, ui: &mut Ui, risk: Risk, on: bool, title: &str, about: &str) {
    setting_row(ui, title, about, |ui, _| {
        let words = if on { "Turn off" } else { "Turn on" };
        let name = format!("{words}: {title}");
        let mut button = Button::new(words).name(&name);
        if !on {
            button = button.icon(Icon::Shield);
        }
        if ui.add(button).clicked() {
            app.toggle_risky(risk, !on);
        }
    });
}

const METHODS: [(SingletonMode, &str, &str); 3] = [
    (
        SingletonMode::EventName,
        "Event name",
        "Holds the name ROBLOX_singletonEvent, which current tools use.",
    ),
    (
        SingletonMode::MutexName,
        "Mutex name",
        "Holds the name ROBLOX_singletonMutex, as the original app did. It is assumed that \
         this alone is no longer enough.",
    ),
    (SingletonMode::Both, "Both", "Holds both names."),
];

fn multi_instance(app: &mut App, ui: &mut Ui) {
    let launch = &app.editing.launch;
    let on = launch.multi_instance && launch.multi_instance_risk_accepted;
    let cookie = launch.hold_client_cookie_file;
    section(ui, "Running several clients", |ui| {
        let about = if on {
            "On. Accounts can be launched together."
        } else {
            "Off. Launching more than one account is refused until this is on."
        };
        let title = "Allow several Roblox clients at once";
        risky(app, ui, Risk::MultiInstance, on, title, about);
    });
    section(ui, "Method", |ui| {
        for (value, name, about) in METHODS {
            setting_row(ui, name, about, |ui, _| {
                ui.add_enabled_ui(on, |ui| {
                    let mode = &mut app.editing.launch.singleton_mode;
                    widgets::radio(ui, mode, value, "").widget_info(|| {
                        WidgetInfo::selected(Role::RadioButton, on, *mode == value, name)
                    });
                });
            });
        }
    });
    widgets::hint(ui, "Tools disagree on the name. Try another if one fails.");
    section(ui, "Cookie file", |ui| {
        let about = "Meant to avoid error 773 when several accounts teleport.";
        let title = "Hold the client cookie file open";
        risky(app, ui, Risk::CookieFile, cookie, title, about);
    });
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

fn local_api(app: &mut App, ui: &mut Ui) {
    widgets::hint(
        ui,
        "Lets other programs on this PC use the app, once its server is included.",
    );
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
}

fn swatch(ui: &mut Ui, name: &str, value: &mut Colour) {
    setting_row(ui, name, "", |ui, label| {
        let [_, r, g, b] = value.0.to_be_bytes();
        let mut rgb = [r, g, b];
        ui.label(egui::RichText::new(format!("#{:06x}", value.0)).monospace());
        if ui
            .color_edit_button_srgb(&mut rgb)
            .labelled_by(label)
            .changed()
        {
            *value = Colour(u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]));
        }
    });
}

fn themes(app: &mut App, ui: &mut Ui) {
    widgets::hint(ui, "Changes show at once. Apply keeps them.");
    let saved = app.settings.theme.clone();
    let mut theme = app.theme_draft.clone().unwrap_or_else(|| saved.clone());
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        for (at, (name, ..)) in theme::PRESETS.iter().enumerate() {
            let preset = theme::preset(at);
            let mut button = Button::new(name);
            if preset == theme {
                button = button.icon(Icon::Check);
            }
            if ui.add(button).clicked() {
                theme = preset;
            }
        }
    });
    section(ui, "Colours", |ui| {
        swatch(ui, "Background", &mut theme.background);
        swatch(ui, "Fields and dialogs", &mut theme.surface);
        swatch(ui, "Text", &mut theme.text);
        swatch(ui, "Accent", &mut theme.accent);
        swatch(ui, "Borders", &mut theme.border);
    });
    // The status colours follow the background, so this does too.
    theme.dark = theme::Palette::new(&theme).dark;
    let lowest = theme::contrast(theme.text, theme.background)
        .min(theme::contrast(theme.text, theme.surface));
    if lowest < 4.5 {
        ui.add_space(8.0);
        let words =
            format!("Text may be hard to read: contrast {lowest:.1} to 1. Aim for 4.5 or more.");
        widgets::remark(ui, Icon::Warn, Tone::Warning, &words);
    }
    let changed = theme != saved;
    app.theme_draft = changed.then_some(theme);
    let answers = widgets::footer(
        ui,
        &[
            Button::new("Apply theme").primary().enabled(changed),
            Button::new("Undo changes").enabled(changed),
        ],
        &[],
    );
    if answers[0].clicked() {
        app.save_theme();
    }
    if answers[1].clicked() {
        app.theme_draft = None;
    }
}

fn backups(app: &mut App, ui: &mut Ui) {
    widgets::hint(
        ui,
        "The previous version of the account file is kept every time it is saved.",
    );
    ui.add_space(8.0);
    let mut chosen = None;
    match &app.backups {
        None => widgets::working(ui, "Looking for backups\u{2026}"),
        Some(backups) if backups.is_empty() => {
            widgets::hint(ui, "There are no backups yet.");
        }
        Some(backups) => {
            let columns = [Width::Share(1.0), Width::Fixed(90.0), Width::Fixed(100.0)];
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::table_header(
                ui,
                &[
                    ("Backup", columns[0], false),
                    ("Size", columns[1], true),
                    ("", columns[2], false),
                ],
            );
            let p = widgets::palette(ui);
            for backup in backups {
                let size = vec2(ui.available_width(), theme::SETTINGS_ROW);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                widgets::row_back(ui, rect, false, false);
                let cells = widgets::columns(rect, &columns);
                widgets::line(
                    ui.painter(),
                    cells[0].left_center(),
                    egui::Align2::LEFT_CENTER,
                    cells[0].width(),
                    &when(backup.taken_at),
                    Type::Body,
                    p.text,
                );
                widgets::line(
                    ui.painter(),
                    cells[1].right_center() - vec2(8.0, 0.0),
                    egui::Align2::RIGHT_CENTER,
                    cells[1].width(),
                    &format!("{} KB", backup.bytes.div_ceil(1024)),
                    Type::Body,
                    p.text3,
                );
                let area = cells[2].shrink2(vec2(4.0, 6.0));
                if ui.put(area, Button::new("Restore\u{2026}")).clicked() {
                    chosen = Some(backup.clone());
                }
            }
        }
    }
    if let Some(backup) = chosen {
        app.ask_restore(backup);
    }
}

fn password(app: &mut App, ui: &mut Ui) {
    widgets::hint(
        ui,
        "Backups made before the change keep their old protection.",
    );
    ui.add_space(8.0);
    ui.set_max_width(420.0);
    let entered = protection(ui, &mut app.new_key);
    error(ui, &app.new_key.error);
    ui.add_space(8.0);
    let change = Button::new("Change protection")
        .primary()
        .busy(app.new_key.busy);
    if ui.add(change).clicked() || entered {
        app.change_password();
    }
}
