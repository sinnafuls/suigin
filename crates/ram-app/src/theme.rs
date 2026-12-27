//! Colours, spacing and fonts.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Visuals,
};
use ram_core::settings::{Colour, Theme};

/// The light preset. The dark one is `Theme::default()`.
pub(crate) fn light() -> Theme {
    Theme {
        dark: false,
        background: Colour(0xf3f4f6),
        surface: Colour(0xffffff),
        text: Colour(0x1b1d21),
        accent: Colour(0x1a5fd0),
        border: Colour(0xbfc4cd),
    }
}

pub(crate) fn colour(c: Colour) -> Color32 {
    let [_, r, g, b] = c.0.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

fn mix(a: Color32, b: Color32, part: f32) -> Color32 {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part) as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

/// WCAG contrast ratio, from 1 to 21.
pub(crate) fn contrast(a: Colour, b: Colour) -> f32 {
    let luminance = |c: Colour| {
        let c = colour(c);
        let linear = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Colours that carry meaning. Always shown with a word as well.
pub(crate) struct Status {
    pub good: Color32,
    pub caution: Color32,
    pub bad: Color32,
    pub busy: Color32,
}

pub(crate) fn status(dark: bool) -> Status {
    let pick = |on_dark: u32, on_light: u32| colour(Colour(if dark { on_dark } else { on_light }));
    Status {
        good: pick(0x5fcf80, 0x17692f),
        caution: pick(0xf0b84a, 0x855400),
        bad: pick(0xff7b72, 0xb42318),
        busy: pick(0x6cb6ff, 0x0b5cad),
    }
}

pub(crate) fn apply(ctx: &egui::Context, theme: &Theme) {
    let [background, surface, text, accent, border] = [
        theme.background,
        theme.surface,
        theme.text,
        theme.accent,
        theme.border,
    ]
    .map(colour);
    let mut visuals = if theme.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.override_text_color = Some(text);
    visuals.weak_text_color = Some(mix(text, background, 0.3));
    visuals.panel_fill = background;
    visuals.window_fill = surface;
    visuals.window_stroke = Stroke::new(1.0, border);
    visuals.extreme_bg_color = surface;
    visuals.faint_bg_color = mix(background, surface, 0.5);
    visuals.hyperlink_color = accent;
    visuals.selection.bg_fill = mix(surface, accent, 0.28);
    visuals.selection.stroke = Stroke::new(1.0, accent);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, border);
    for (widget, shade) in [
        (&mut widgets.inactive, 0.06),
        (&mut widgets.hovered, 0.12),
        (&mut widgets.active, 0.18),
        (&mut widgets.open, 0.10),
    ] {
        widget.bg_fill = mix(surface, text, shade);
        widget.weak_bg_fill = widget.bg_fill;
    }
    // Outlines make fields and buttons visible on either background.
    widgets.inactive.bg_stroke = Stroke::new(1.0, border);
    widgets.hovered.bg_stroke = Stroke::new(1.0, accent);
    widgets.active.bg_stroke = Stroke::new(1.5, accent);

    ctx.set_theme(if theme.dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
        style.spacing.interact_size.y = 22.0;
        style.text_styles = [
            (TextStyle::Small, 11.5),
            (TextStyle::Body, 13.5),
            (TextStyle::Button, 13.5),
            (TextStyle::Heading, 17.0),
        ]
        .map(|(name, size)| (name, FontId::proportional(size)))
        .into_iter()
        .chain([(TextStyle::Monospace, FontId::monospace(13.0))])
        .collect();
    });
}

/// Uses the fonts Windows ships. Anything else is found by the system fallback.
pub(crate) fn install_fonts(ctx: &egui::Context) {
    let folder = std::env::var_os("WINDIR")
        .map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from)
        .join("Fonts");
    let mut fonts = FontDefinitions::empty();
    let families = [
        (FontFamily::Proportional, ["segoeui.ttf", "seguisym.ttf"]),
        (FontFamily::Monospace, ["consola.ttf", "segoeui.ttf"]),
    ];
    for (family, files) in families {
        for file in files {
            if !fonts.font_data.contains_key(file) {
                let Ok(bytes) = std::fs::read(folder.join(file)) else {
                    continue;
                };
                let data = Arc::new(FontData::from_owned(bytes));
                fonts.font_data.insert(file.to_owned(), data);
            }
            let list = fonts.families.entry(family.clone()).or_default();
            list.push(file.to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_presets_are_readable() {
        for theme in [Theme::default(), light()] {
            for back in [theme.background, theme.surface] {
                assert!(contrast(theme.text, back) >= 7.0, "{theme:?}");
                assert!(contrast(theme.accent, back) >= 4.5, "{theme:?}");
            }
            let shades = status(theme.dark);
            for shade in [shades.good, shades.caution, shades.bad, shades.busy] {
                let shade = Colour(u32::from_be_bytes([0, shade.r(), shade.g(), shade.b()]));
                assert!(
                    contrast(shade, theme.background) >= 4.5,
                    "{theme:?} {shade:?}"
                );
            }
        }
    }
}
