//! The keys that launch a group.

use eframe::egui::{
    self, Align2, Key, Pos2, Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, vec2,
};
use ram_core::Explanation;
use ram_core::groups::GroupConfig;

use super::super::schedules::group_label;
use crate::app::App;
use crate::icons::Icon;
use crate::theme::{self, Type};
use crate::widgets::{self, Tone, setting_row};
use crate::win;

/// The hotkey text for a press of `key`, such as `Ctrl+Alt+1`. `None` for a key
/// that cannot be one, or one that would take over ordinary typing.
pub(crate) fn hotkey_text(
    key: Key,
    physical: Option<Key>,
    modifiers: egui::Modifiers,
    windows: bool,
) -> Option<String> {
    let digit = |k: Key| k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_digit();
    let letter = |k: Key| k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_uppercase();
    let function = |k: Key| {
        k.name()
            .strip_prefix('F')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n))
    };
    // Shift turns digits into symbols, and other alphabets have no letters:
    // the key's place tells then.
    let key = match physical {
        Some(place) if digit(place) => place,
        Some(place) if !letter(key) && !function(key) && letter(place) => place,
        _ => key,
    };
    if !(digit(key) || letter(key) || function(key)) {
        return None;
    }
    let held = [
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (windows, "Win"),
    ];
    // Shift alone still types.
    if !(function(key) || modifiers.ctrl || modifiers.alt || windows) {
        return None;
    }
    let mut words: Vec<&str> = held.iter().filter(|h| h.0).map(|h| h.1).collect();
    words.push(key.name());
    Some(words.join("+"))
}

pub(super) fn section(app: &mut App, ui: &mut Ui, group: &str) {
    let mut config = app.groups.data.config_or_default(group);
    let before = config.hotkey.clone();
    widgets::section(ui, "Keyboard shortcut", |ui| {
        setting_row(
            ui,
            "Hotkey",
            "Launches this group, even while Suigin is not in front.",
            |ui, _| field(app, ui, &mut config),
        );
    });
    if let Some(why) = &app.groups.hotkey_error {
        let words = format!("{} {}", why.message, why.next_step);
        widgets::remark(ui, Icon::Error, Tone::Error, &words);
    } else if app.groups.recording {
        widgets::hint(
            ui,
            "Press Ctrl, Alt or Win with a letter or digit, or a function key. \
             Esc cancels, Delete removes the hotkey.",
        );
    }
    if config.hotkey != before {
        app.save_group(config);
    }
}

fn field(app: &mut App, ui: &mut Ui, config: &mut GroupConfig) {
    let p = widgets::palette(ui);
    {
        let (rect, response) = ui.allocate_exact_size(vec2(130.0, theme::CONTROL), Sense::click());
        let recording = app.groups.recording;
        let shown = config.hotkey.as_deref().map(|k| k.replace('+', " "));
        let (words, colour) = match (&shown, recording) {
            (_, true) => ("Press keys\u{2026}", p.text3),
            (Some(key), false) => (key.as_str(), p.text),
            (None, false) => ("None", p.text3),
        };
        let spoken = format!("Hotkey: {words}. Press to record a new one");
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        let edge = if recording { p.accent } else { p.border };
        ui.painter().rect(
            rect,
            theme::RADIUS_CONTROL,
            p.background,
            Stroke::new(1.0, edge),
            StrokeKind::Inside,
        );
        widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
        widgets::line(
            ui.painter(),
            Pos2::new(rect.left() + 9.0, rect.center().y),
            Align2::LEFT_CENTER,
            rect.width() - 14.0,
            words,
            Type::Body,
            colour,
        );
        if response.clicked() && !recording {
            response.request_focus();
            app.groups.recording = true;
            app.groups.hotkey_error = None;
        } else if recording {
            record(app, ui, config);
            if !response.has_focus() {
                app.groups.recording = false;
            }
        }
    }
}

/// Reads the keys pressed while the hotkey field records.
fn record(app: &mut App, ui: &mut Ui, config: &mut GroupConfig) {
    let mut pressed = Vec::new();
    ui.input_mut(|i| {
        let held = i.modifiers;
        i.events.retain(|event| {
            match event {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } => pressed.push((*key, *physical_key, *modifiers)),
                // Ctrl with C, X or V arrives as a clipboard event instead.
                egui::Event::Copy => pressed.push((Key::C, None, held)),
                egui::Event::Cut => pressed.push((Key::X, None, held)),
                egui::Event::Paste(_) => pressed.push((Key::V, None, held)),
                egui::Event::Text(_) => {}
                _ => return true,
            }
            false
        });
    });
    let windows = win::windows_key_down();
    for (key, physical, modifiers) in pressed {
        let plain = !(modifiers.ctrl || modifiers.alt || modifiers.shift || windows);
        match key {
            Key::Escape | Key::Tab => {}
            Key::Delete | Key::Backspace if plain => config.hotkey = None,
            _ => {
                let Some(text) = hotkey_text(key, physical, modifiers, windows) else {
                    continue;
                };
                let other = app.groups.data.configs.iter().find(|c| {
                    let keys = c.hotkey.as_deref();
                    c.group != config.group && keys.is_some_and(|k| k.eq_ignore_ascii_case(&text))
                });
                match other {
                    Some(other) => {
                        let name = group_label(&other.group);
                        app.groups.hotkey_error = Some(Explanation {
                            message: format!("{text} already launches {name}."),
                            next_step: "Choose other keys, or change that group first.".to_owned(),
                        });
                    }
                    None => config.hotkey = Some(text),
                }
            }
        }
        app.groups.recording = false;
        break;
    }
}
