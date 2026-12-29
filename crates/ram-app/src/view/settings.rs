//! Settings pages. Only settings that do something, or need a risk notice.

mod about;
pub(crate) mod captcha;
mod client_path;
pub(crate) mod config;
mod launching;
mod local_api;
mod notifications;
mod power;
pub(crate) mod privacy;
pub(crate) mod proxies;
pub(crate) mod remote;
pub(crate) mod reports;
pub(crate) mod scripts;
pub(crate) mod search;
mod watcher;
mod windows;

use std::time::Duration;

use eframe::egui::{self, Sense, Ui, WidgetInfo, accesskit::Role, vec2};
use ram_core::settings::{Colour, RegionSettings, SingletonMode};
use ram_engine::Helper;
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
            search::field(app, ui);
            // The pages do not all fit a low window at a high zoom.
            let tabs = egui::ScrollArea::vertical().id_salt("pages");
            tabs.show(ui, |ui| {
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
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| {
            if search::results(app, ui) {
                return;
            }
            search::begin(app, ui);
            // It fills the page and scrolls by itself.
            if tab == Tab::Config {
                return config::show(app, ui);
            }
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
                                Tab::General => {
                                    general(app, ui);
                                    power::show(app, ui);
                                }
                                Tab::Launching => {
                                    launching::show(app, ui);
                                    client_path::show(app, ui);
                                }
                                Tab::MultiInstance => multi_instance(app, ui),
                                Tab::Watcher => watcher::show(app, ui),
                                Tab::Scripts => scripts::show(app, ui),
                                Tab::Windows => windows::show(app, ui),
                                Tab::Notifications => notifications::show(app, ui),
                                Tab::Captcha => captcha::show(app, ui),
                                Tab::Proxies => proxies::show(app, ui),
                                Tab::Privacy => privacy::show(app, ui),
                                Tab::LocalApi => local_api::show(app, ui),
                                Tab::Remote => remote::show(app, ui),
                                Tab::Themes => themes(app, ui),
                                Tab::Config => {}
                                Tab::Backups => backups(app, ui),
                                Tab::Password => password(app, ui),
                                Tab::About => about::show(app, ui),
                            }
                        });
                });
        });
    if settled(ui.ctx(), &app.dialog) {
        app.commit_settings();
    }
}

/// A number with a unit, named by its row.
fn number<T: egui::emath::Numeric>(
    ui: &mut Ui,
    label: egui::Id,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    unit: &str,
) {
    let field = egui::DragValue::new(value).range(range).suffix(unit);
    ui.add(field).labelled_by(label);
}

/// A whole number of seconds, kept as a `Duration`.
fn seconds(
    ui: &mut Ui,
    label: egui::Id,
    value: &mut Duration,
    range: std::ops::RangeInclusive<u64>,
) {
    let mut whole = value.as_secs();
    let field = egui::DragValue::new(&mut whole)
        .range(range)
        .suffix(" seconds");
    if ui.add(field).labelled_by(label).changed() {
        *value = Duration::from_secs(whole);
    }
}

/// A switch with a number that means something only while it is on.
fn optional<T: egui::emath::Numeric>(
    ui: &mut Ui,
    (title, about): (&str, &str),
    value: &mut Option<T>,
    start: T,
    range: std::ops::RangeInclusive<T>,
    unit: &str,
) {
    setting_row(ui, title, about, |ui, label| {
        let mut on = value.is_some();
        let mut shown = value.unwrap_or(start);
        let field = egui::DragValue::new(&mut shown).range(range).suffix(unit);
        if ui.add_enabled(on, field).labelled_by(label).changed() {
            *value = Some(shown);
        }
        if switch(ui, &mut on, title).changed() {
            *value = on.then_some(start);
        }
    });
}

/// A switch that is its whole row.
fn flag(ui: &mut Ui, title: &str, about: &str, value: &mut bool) {
    setting_row(ui, title, about, |ui, _| {
        switch(ui, value, title);
    });
}

fn general(app: &mut App, ui: &mut Ui) {
    let updates = app.services.updates.is_some();
    let general = &mut app.editing.general;
    section(ui, "Account list", |ui| {
        flag(ui, "Show groups", "", &mut general.show_groups);
        flag(
            ui,
            "Double-click launches",
            "Instead of editing the alias.",
            &mut general.double_click_launch,
        );
        flag(
            ui,
            "Hide usernames, display names and user IDs",
            "For streams and screenshots.",
            &mut general.hide_usernames,
        );
        optional(
            ui,
            (
                "Mark accounts not used for a while",
                "A clock beside the last use.",
            ),
            &mut general.aging_days,
            20,
            1..=3650,
            " days",
        );
    });
    section(ui, "Pictures", |ui| {
        flag(
            ui,
            "Show pictures",
            "Faces and game icons, loaded from Roblox.",
            &mut general.show_images,
        );
    });
    section(ui, "Presence", |ui| {
        flag(
            ui,
            "Show who is online or in a game",
            "",
            &mut general.show_presence,
        );
        setting_row(ui, "Check every", "", |ui, label| {
            ui.add_enabled_ui(general.show_presence, |ui| {
                seconds(ui, label, &mut general.presence_interval, 30..=3600);
            });
        });
    });
    section(ui, "App", |ui| {
        flag(
            ui,
            "Keep an activity history",
            "Launches, disconnects and the like, for 14 days. Shown under Running.",
            &mut general.keep_history,
        );
        flag(
            ui,
            "Start with Windows",
            "Only for your Windows user.",
            &mut general.start_with_windows,
        );
        flag(
            ui,
            "Minimize to tray",
            "An icon by the clock. Minimizing hides the window there.",
            &mut general.minimise_to_tray,
        );
        if updates {
            flag(
                ui,
                "Check for updates",
                "Once a day. Nothing is installed without your press.",
                &mut general.check_for_updates,
            );
        }
        setting_row(ui, "Recent games to keep", "", |ui, label| {
            number(ui, label, &mut general.max_recent_games, 0..=100, "");
        });
        flag(
            ui,
            "Save passwords",
            "When you paste one or change it here. Encrypted with your accounts.",
            &mut general.save_passwords,
        );
    });
    regions(app, ui);
    let settings = &app.editing.general;
    let on = settings.auto_refresh_cookies && settings.auto_refresh_risk_accepted;
    section(ui, "Sign-ins", |ui| {
        let about = "Asks Roblox about every account, a few at a time.";
        setting_row(ui, "Check all sign-ins", about, |ui, _| {
            if app.checking.is_some() {
                app.checking_button(ui);
            } else if ui.add(Button::new("Check all")).clicked() {
                app.check_all();
            }
        });
        let about = if on {
            "On. Signs old accounts out everywhere else when it renews them."
        } else {
            "Off. A sign-in is renewed only when Roblox does it by itself."
        };
        let title = "Renew old sign-ins by itself";
        risky(app, ui, Risk::AutoRefresh, on, title, about);
        optional(
            ui,
            (
                "Call a sign-in old",
                "A session check says so after this long without a new one.",
            ),
            &mut app.editing.general.stale_days,
            30,
            1..=3650,
            " days",
        );
    });
}

fn regions(app: &mut App, ui: &mut Ui) {
    let on = app.editing.regions.on();
    section(ui, "Server regions", |ui| {
        let about = "A Show regions button on the server list. Sends server IP addresses to \
                     the service below.";
        risky(app, ui, Risk::Regions, on, "Show where servers are", about);
        let regions = &mut app.editing.regions;
        let address = &mut regions.lookup_address;
        let about = if address.is_empty() || RegionSettings::usable_address(address) {
            "An https address with <ip> in it. There is no default."
        } else {
            "Not used: it must start with https:// and contain <ip>."
        };
        setting_row(ui, "Lookup address", about, |ui, label| {
            wide_field(ui, label, address);
        });
        let about = "<name> stands for a field of the service's reply.";
        setting_row(ui, "Region format", about, |ui, label| {
            wide_field(ui, label, &mut regions.format);
        });
    });
}

/// A text field wide enough for an address. The row would otherwise only give
/// it the room its control took the frame before.
fn wide_field(ui: &mut Ui, label: egui::Id, text: &mut String) {
    const WIDTH: f32 = 240.0;
    ui.set_min_width(WIDTH);
    let edit = egui::TextEdit::singleline(text).desired_width(WIDTH);
    widgets::field(ui, edit).labelled_by(label);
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
    let (mut choose, mut start, mut remove) = (false, false, false);
    let program = app.editing.launch.multi_instance_helper.clone();
    let state = app.engine.helper();
    section(ui, "Helper program", |ui| {
        let about = program.as_ref().map_or_else(
            || "For a multi-instance program of another maker. None chosen.".to_owned(),
            |path| path.display().to_string(),
        );
        setting_row(ui, "Program", &about, |ui, _| {
            let button = Button::new("Choose\u{2026}").name("Choose the helper program");
            choose = ui.add(button).clicked();
            let button = Button::new("Remove").name("Remove the helper program");
            remove = program.is_some() && ui.add(button).clicked();
        });
        if program.is_some() {
            let about = match state {
                Some(Helper::Running) => "Running.",
                Some(Helper::Stopped) => "Not running.",
                Some(Helper::Missing) => "The file is not there.",
                None if on => "Not checked yet.",
                None => "Checked while several clients are allowed.",
            };
            setting_row(ui, "State", about, |ui, _| {
                let stopped = state != Some(Helper::Running);
                let button = Button::new("Start helper").enabled(on && stopped);
                start = ui.add(button).clicked();
            });
        }
    });
    if choose {
        app.choose_helper();
    }
    if remove {
        app.editing.launch.multi_instance_helper = None;
    }
    if start {
        app.start_helper();
    }
    section(ui, "Cookie file", |ui| {
        let about = "Meant to avoid error 773 when several accounts teleport.";
        let title = "Hold the client cookie file open";
        risky(app, ui, Risk::CookieFile, cookie, title, about);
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
    if ui
        .add(Button::new("Import an account export\u{2026}"))
        .clicked()
    {
        app.open_export_import();
    }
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
        "Your backups change with it. You are told if one could not be changed.",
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
