//! The design's icons, rasterised from their SVGs at the screen's scale.

use std::collections::HashMap;

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use resvg::{tiny_skia, usvg};

macro_rules! icons {
    ($($name:ident => $file:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[allow(dead_code, reason = "the whole set, for the screens still to come")]
        pub(crate) enum Icon {
            $($name,)*
        }

        impl Icon {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name,)*];

            fn svg(self) -> &'static str {
                match self {
                    $(Self::$name => include_str!(concat!("../assets/", $file, ".svg")),)*
                }
            }
        }
    };
}

icons! {
    Account => "icons/account",
    Ban => "icons/ban",
    Bell => "icons/bell",
    Bolt => "icons/bolt",
    Check => "icons/check",
    Clock => "icons/clock",
    Close => "icons/close",
    Code => "icons/code",
    Copy => "icons/copy",
    Dot => "icons/dot",
    Down => "icons/down",
    Download => "icons/download",
    Error => "icons/error",
    External => "icons/external",
    EyeOff => "icons/eyeoff",
    Focus => "icons/focus",
    Folder => "icons/folder",
    Games => "icons/games",
    Grid => "icons/grid",
    Grip => "icons/grip",
    Home => "icons/home",
    Info => "icons/info",
    Key => "icons/key",
    Left => "icons/left",
    List => "icons/list",
    Lock => "icons/lock",
    Min => "icons/min",
    More => "icons/more",
    OkCircle => "icons/okc",
    Pause => "icons/pause",
    Play => "icons/play",
    Plus => "icons/plus",
    Refresh => "icons/refresh",
    Right => "icons/right",
    Ring => "icons/ring",
    Running => "icons/running",
    Search => "icons/search",
    Settings => "icons/settings",
    Shield => "icons/shield",
    Star => "icons/star",
    Studio => "icons/studio",
    Trash => "icons/trash",
    Unknown => "icons/unknown",
    Up => "icons/up",
    User => "icons/user",
    Warn => "icons/warn",
    Mark => "brand/suigin-mark",
}

/// Renders `svg` into a `px` by `px` square, premultiplied RGBA.
pub(crate) fn rasterise(svg: &str, px: u32) -> Option<tiny_skia::Pixmap> {
    // `currentColor` becomes white, which the tint then colours.
    let svg = svg.replace("currentColor", "#ffffff");
    let tree =
        usvg::Tree::from_str(&svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let scale = px as f32 / size.width().max(size.height());
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(pixmap)
}

/// The app icon for the window and the taskbar.
pub(crate) fn app_icon() -> Option<egui::IconData> {
    let pixmap = rasterise(include_str!("../assets/brand/suigin-icon.svg"), 256)?;
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Some(egui::IconData {
        rgba,
        width: 256,
        height: 256,
    })
}

type Cache = HashMap<(Icon, u32), egui::TextureHandle>;

fn texture(ctx: &egui::Context, icon: Icon, px: u32) -> Option<egui::TextureId> {
    let id = egui::Id::unique("icons");
    let cached = ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Cache>(id)
            .get(&(icon, px))
            .map(egui::TextureHandle::id)
    });
    if cached.is_some() {
        return cached;
    }
    let pixmap = rasterise(icon.svg(), px)?;
    let image =
        egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], pixmap.data());
    let handle = ctx.load_texture("icon", image, egui::TextureOptions::LINEAR);
    let texture = handle.id();
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Cache>(id)
            .insert((icon, px), handle);
    });
    Some(texture)
}

/// Paints `icon` with its centre at `centre`, `size` points wide, turned by
/// `angle` radians.
pub(crate) fn paint_turned(
    painter: &egui::Painter,
    icon: Icon,
    centre: Pos2,
    size: f32,
    colour: Color32,
    angle: f32,
) {
    let scale = painter.ctx().pixels_per_point();
    let px = (size * scale).round().max(1.0) as u32;
    let Some(texture) = texture(painter.ctx(), icon, px) else {
        return;
    };
    // On whole pixels, so that the lines stay sharp.
    let side = px as f32 / scale;
    let corner = centre - Vec2::splat(side / 2.0);
    let corner = Pos2::new(
        (corner.x * scale).round() / scale,
        (corner.y * scale).round() / scale,
    );
    let rect = Rect::from_min_size(corner, Vec2::splat(side));
    let mut mesh = egui::Mesh::with_texture(texture);
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    mesh.add_rect_with_uv(rect, uv, colour);
    if angle != 0.0 {
        mesh.rotate(egui::emath::Rot2::from_angle(angle), rect.center());
    }
    painter.add(mesh);
}

pub(crate) fn paint(painter: &egui::Painter, icon: Icon, centre: Pos2, size: f32, colour: Color32) {
    paint_turned(painter, icon, centre, size, colour, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws_something() {
        for &icon in Icon::ALL {
            let pixmap = rasterise(icon.svg(), 32).unwrap();
            assert!(pixmap.pixels().iter().any(|p| p.alpha() > 0), "{icon:?}");
        }
        assert!(app_icon().is_some());
    }
}
