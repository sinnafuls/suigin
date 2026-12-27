//! Colours, sizes, type and fonts.
//!
//! Five colours are editable ([`Theme`]); [`Palette`] derives every other one.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Visuals,
};
use ram_core::settings::{Colour, Theme};

// ------------------------------------------------------------------ numbers

pub(crate) const TITLE_BAR: f32 = 40.0;
pub(crate) const SIDEBAR: f32 = 168.0;
pub(crate) const SIDEBAR_COLLAPSED: f32 = 48.0;
/// Below this width the sidebar collapses and the side panel opens on demand.
pub(crate) const NARROW: f32 = 1000.0;
pub(crate) const SIDE_PANEL: f32 = 272.0;
pub(crate) const LAUNCH_BAR: f32 = 48.0;
pub(crate) const GROUP_ROW: f32 = 28.0;
pub(crate) const TABLE_HEADER: f32 = 28.0;
#[allow(dead_code, reason = "for the screens still to come")]
pub(crate) const TABLE_ROW: f32 = 32.0;
pub(crate) const ACCOUNT_ROW: f32 = 30.0;
pub(crate) const SETTINGS_ROW: f32 = 40.0;
pub(crate) const CONTROL: f32 = 28.0;
pub(crate) const SWITCH: egui::Vec2 = egui::vec2(32.0, 18.0);
pub(crate) const CHECKBOX: f32 = 14.0;
pub(crate) const ICON: f32 = 16.0;
pub(crate) const FACE_ROW: f32 = 20.0;
#[allow(dead_code, reason = "for the screens still to come")]
pub(crate) const FACE_HEADER: f32 = 40.0;
pub(crate) const FACE_TILE: f32 = 88.0;

pub(crate) const RADIUS_CHECKBOX: CornerRadius = CornerRadius::same(4);
pub(crate) const RADIUS_CONTROL: CornerRadius = CornerRadius::same(6);
pub(crate) const RADIUS_CARD: CornerRadius = CornerRadius::same(8);
pub(crate) const RADIUS_DIALOG: CornerRadius = CornerRadius::same(10);

// --------------------------------------------------------------------- type

const MEDIUM: &str = "medium";
const SEMIBOLD: &str = "semibold";

/// The type styles of the design.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Type {
    FirstRun,
    Dialog,
    Page,
    Body,
    Strong,
    Secondary,
}

impl Type {
    pub fn font(self) -> FontId {
        let named = |name: &str| FontFamily::Name(name.into());
        let (size, family) = match self {
            Self::FirstRun => (20.0, named(SEMIBOLD)),
            Self::Dialog => (15.0, named(SEMIBOLD)),
            Self::Page => (14.0, named(SEMIBOLD)),
            Self::Body => (13.0, FontFamily::Proportional),
            Self::Strong => (13.0, named(MEDIUM)),
            Self::Secondary => (12.0, FontFamily::Proportional),
        };
        FontId::new(size, family)
    }

    pub fn line_height(self) -> f32 {
        match self {
            Self::FirstRun => 26.0,
            Self::Dialog | Self::Page => 20.0,
            Self::Body | Self::Strong => 18.0,
            Self::Secondary => 16.0,
        }
    }

    /// Text in this style, for `ui.label`.
    pub fn text(self, text: impl Into<String>) -> egui::RichText {
        egui::RichText::new(text)
            .font(self.font())
            .line_height(Some(self.line_height()))
    }
}

// ------------------------------------------------------------------ colours

/// The five built-in themes. The first is `Theme::default()`.
pub(crate) const PRESETS: [(&str, bool, [u32; 5]); 5] = [
    (
        "Black",
        true,
        [0x000000, 0x0b0b0c, 0xf3f3f4, 0xf3f3f4, 0x28282b],
    ),
    (
        "White",
        false,
        [0xffffff, 0xf7f7f8, 0x18181b, 0x18181b, 0xdcdce0],
    ),
    (
        "Ember",
        true,
        [0x101010, 0x191919, 0xf2f0ee, 0xf6934a, 0x323130],
    ),
    (
        "Slate",
        true,
        [0x0f141a, 0x161d25, 0xe8edf2, 0x7db7f0, 0x2a3541],
    ),
    (
        "Paper",
        false,
        [0xfbfbfa, 0xffffff, 0x22262b, 0x1f5fbf, 0xd9dcdf],
    ),
];

pub(crate) fn preset(at: usize) -> Theme {
    let (_, dark, [background, surface, text, accent, border]) = PRESETS[at.min(PRESETS.len() - 1)];
    Theme {
        dark,
        background: Colour(background),
        surface: Colour(surface),
        text: Colour(text),
        accent: Colour(accent),
        border: Colour(border),
    }
}

/// The light preset. The dark one is `Theme::default()`.
pub(crate) fn light() -> Theme {
    preset(1)
}

pub(crate) fn colour(c: Colour) -> Color32 {
    let [_, r, g, b] = c.0.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// `background + (source - background) * amount`, in sRGB.
fn mix(background: Color32, source: Color32, amount: f32) -> Color32 {
    let channel = |a: u8, b: u8| {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * amount)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(
        channel(background.r(), source.r()),
        channel(background.g(), source.g()),
        channel(background.b(), source.b()),
    )
}

fn luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// WCAG contrast ratio, from 1 to 21.
pub(crate) fn contrast(a: Colour, b: Colour) -> f32 {
    let (a, b) = (luminance(colour(a)), luminance(colour(b)));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Every colour the widgets paint with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Palette {
    pub dark: bool,
    pub background: Color32,
    pub surface: Color32,
    pub text: Color32,
    pub accent: Color32,
    pub border: Color32,
    /// Table cells, icons, labels.
    pub text2: Color32,
    /// Secondary text, placeholders.
    pub text3: Color32,
    /// Selected rows, active navigation, hovered buttons.
    pub selected: Color32,
    /// Behind avatars.
    pub raised: Color32,
    /// Hovered rows.
    pub hover: Color32,
    pub row_line: Color32,
    pub on_accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
}

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        let [background, surface, text, accent, border] = [
            theme.background,
            theme.surface,
            theme.text,
            theme.accent,
            theme.border,
        ]
        .map(colour);
        let dark = luminance(background) < 0.2;
        let status =
            |on_dark: u32, on_light: u32| colour(Colour(if dark { on_dark } else { on_light }));
        let part = |amount| mix(background, text, amount);
        Self {
            dark,
            background,
            surface,
            text,
            accent,
            border,
            text2: part(0.82),
            text3: part(0.65),
            selected: part(0.12),
            raised: part(0.09),
            hover: part(0.06),
            row_line: mix(background, border, 0.62),
            on_accent: if luminance(accent) > 0.18 {
                Color32::BLACK
            } else {
                Color32::WHITE
            },
            success: status(0x4cc38a, 0x18794e),
            warning: status(0xf5b14c, 0x8f5200),
            error: status(0xff8a7a, 0xc62a1b),
        }
    }
}

fn palette_id() -> egui::Id {
    egui::Id::unique("palette")
}

/// The colours in use. Black theme until [`apply`] has run.
pub(crate) fn palette(ctx: &egui::Context) -> Palette {
    ctx.data(|data| data.get_temp(palette_id()))
        .unwrap_or_else(|| Palette::new(&Theme::default()))
}

/// Sets the palette and the look of egui's own widgets. `animate` follows the
/// Windows animation setting.
pub(crate) fn apply(ctx: &egui::Context, theme: &Theme, animate: bool) {
    let p = Palette::new(theme);
    ctx.data_mut(|data| data.insert_temp(palette_id(), p));
    let mut visuals = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let line = Stroke::new(1.0, p.border);
    visuals.override_text_color = Some(p.text);
    visuals.weak_text_color = Some(p.text3);
    visuals.panel_fill = p.background;
    visuals.window_fill = p.surface;
    visuals.window_stroke = line;
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = egui::Shadow::NONE;
    visuals.window_corner_radius = RADIUS_DIALOG;
    visuals.menu_corner_radius = RADIUS_CARD;
    // Text fields.
    visuals.extreme_bg_color = p.background;
    visuals.text_edit_bg_color = Some(p.background);
    visuals.faint_bg_color = p.hover;
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.error;
    visuals.selection.bg_fill = mix(p.background, p.accent, 0.3);
    visuals.selection.stroke = Stroke::new(1.0, p.accent);
    visuals.text_cursor.stroke = Stroke::new(1.0, p.text);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_stroke = line;
    for (widget, fill, stroke) in [
        (&mut widgets.noninteractive, p.background, p.border),
        (&mut widgets.inactive, p.surface, p.border),
        (&mut widgets.hovered, p.selected, p.border),
        (&mut widgets.active, p.selected, p.accent),
        (&mut widgets.open, p.selected, p.border),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, stroke);
        widget.fg_stroke.color = p.text;
        widget.corner_radius = RADIUS_CONTROL;
        widget.expansion = 0.0;
    }

    ctx.set_theme(if p.dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    // A drag starts after 4 points; egui's own threshold is higher.
    ctx.options_mut(|options| options.input_options.max_click_dist = 4.0);
    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();
        style.animation_time = if animate { 0.1 } else { 0.0 };
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.interact_size.y = CONTROL;
        style.spacing.menu_margin = egui::Margin::same(4);
        style.spacing.icon_width = CHECKBOX;
        style.interaction.selectable_labels = false;
        style.text_styles = [
            (TextStyle::Small, Type::Secondary.font()),
            (TextStyle::Body, Type::Body.font()),
            (TextStyle::Button, Type::Strong.font()),
            (TextStyle::Heading, Type::Dialog.font()),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
    });
}

// -------------------------------------------------------------------- fonts

const HANKEN: [(&str, &[u8]); 3] = [
    (
        "hanken-400",
        include_bytes!("../assets/fonts/HankenGrotesk-Regular.ttf"),
    ),
    (
        "hanken-500",
        include_bytes!("../assets/fonts/HankenGrotesk-Medium.ttf"),
    ),
    (
        "hanken-600",
        include_bytes!("../assets/fonts/HankenGrotesk-SemiBold.ttf"),
    ),
];

/// Hanken Grotesk, then the Windows fonts for scripts it lacks. Anything else
/// is found by the system fallback. Must run before the first frame: the type
/// styles name these families.
pub(crate) fn install_fonts(ctx: &egui::Context) {
    let folder = std::env::var_os("WINDIR")
        .map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from)
        .join("Fonts");
    let mut fonts = FontDefinitions::empty();
    for (name, bytes) in HANKEN {
        let data = Arc::new(FontData::from_static(bytes));
        fonts.font_data.insert(name.to_owned(), data);
    }
    let mut windows = |file: &str| {
        let Ok(bytes) = std::fs::read(folder.join(file)) else {
            return false;
        };
        let data = Arc::new(FontData::from_owned(bytes));
        fonts.font_data.insert(file.to_owned(), data);
        true
    };
    let fallback: Vec<String> = ["segoeui.ttf", "seguisym.ttf"]
        .into_iter()
        .filter(|file| windows(file))
        .map(str::to_owned)
        .collect();
    let mono = windows("consola.ttf").then(|| "consola.ttf".to_owned());
    for (family, first) in [
        (FontFamily::Proportional, "hanken-400"),
        (FontFamily::Name(MEDIUM.into()), "hanken-500"),
        (FontFamily::Name(SEMIBOLD.into()), "hanken-600"),
    ] {
        let mut list = vec![first.to_owned()];
        list.extend(fallback.iter().cloned());
        fonts.families.insert(family, list);
    }
    let mut list: Vec<String> = mono.into_iter().collect();
    list.push("hanken-400".to_owned());
    list.extend(fallback);
    fonts.families.insert(FontFamily::Monospace, list);
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_readable() {
        for at in 0..PRESETS.len() {
            let theme = preset(at);
            let p = Palette::new(&theme);
            assert_eq!(p.dark, theme.dark, "{theme:?}");
            for back in [theme.background, theme.surface] {
                assert!(contrast(theme.text, back) >= 7.0, "{theme:?}");
                assert!(contrast(theme.accent, back) >= 4.5, "{theme:?}");
            }
            for shade in [p.success, p.warning, p.error] {
                let shade = Colour(u32::from_be_bytes([0, shade.r(), shade.g(), shade.b()]));
                assert!(
                    contrast(shade, theme.background) >= 4.5,
                    "{theme:?} {shade:?}"
                );
            }
        }
    }

    #[test]
    fn derived_colours_mix_over_the_background() {
        assert_eq!(preset(0), Theme::default());
        let black = Palette::new(&preset(0));
        assert_eq!(black.selected, Color32::from_rgb(29, 29, 29));
        assert_eq!(black.on_accent, Color32::BLACK);
        let white = Palette::new(&preset(1));
        // 255 + (24 - 255) * 0.12, rounded.
        assert_eq!(white.selected, Color32::from_rgb(227, 227, 228));
        assert_eq!(white.on_accent, Color32::WHITE);
    }
}
