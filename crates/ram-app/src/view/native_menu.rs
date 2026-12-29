//! The account menu in a window of its own, so that it can reach past the
//! edges of the app.
//!
//! That window is larger than the menu and is cut to the parts that are drawn.
//! egui can then place the menu and its submenus as it does in any window, with
//! the room of the monitor instead of that of the app.

use std::collections::HashMap;

use eframe::egui::{
    self, Align, Id, LayerId, Layout, Order, Popup, PopupAnchor, PopupKind, Pos2, Rect, Ui,
    ViewportBuilder, ViewportId, containers::menu::menu_style, vec2,
};

use crate::app::App;
use crate::{theme, widgets, win};

/// Room for the menu, or for one submenu, in points.
const SIDE: f32 = 300.0;
/// Passes a part is drawn before it is uncovered. The first only measures it,
/// and the second has to reach the screen.
const SETTLED: u32 = 3;
/// A press that closed the menu ends within this many seconds, usually.
const SAME_CLICK: f64 = 0.4;

#[derive(Default)]
pub(crate) struct State {
    open: Option<Open>,
    opened: u64,
    /// When a press outside closed the last one.
    left_at: Option<f64>,
    /// Keep the menu inside the app, for pictures of the window.
    pub inside: bool,
}

struct Open {
    number: u64,
    /// Both in physical pixels of the screen.
    anchor: Pos2,
    place: Rect,
    window: Option<win::MenuWindow>,
    had_focus: bool,
    /// How many passes in a row each part has been drawn.
    drawn: HashMap<LayerId, u32>,
    shown: Vec<Rect>,
}

impl App {
    /// Opens the account menu at `at`. `false` when it has to be drawn inside
    /// the app instead.
    pub(crate) fn open_native_menu(&mut self, ctx: &egui::Context, at: Pos2) -> bool {
        // egui describes only the main window to a screen reader.
        if self.native_menu.inside
            || self.frame.is_none()
            || ctx.embed_viewports()
            || win::screen_reader()
        {
            return false;
        }
        let Some(inner) = ctx.input(|i| i.viewport().inner_rect) else {
            return false;
        };
        let scale = ctx.pixels_per_point();
        let anchor = ((inner.min + at.to_vec2()).to_vec2() * scale).to_pos2();
        let Some(work) = win::work_area(anchor) else {
            return false;
        };
        let reach = 2.0 * SIDE * scale;
        let place = Rect::from_min_max(
            Pos2::new((anchor.x - reach).max(work.left()), work.top()),
            // Never the whole screen: a driver may take that for a game.
            Pos2::new((anchor.x + reach).min(work.right()), work.bottom() - 2.0),
        );
        self.native_menu.opened += 1;
        self.native_menu.open = Some(Open {
            number: self.native_menu.opened,
            anchor,
            place,
            window: None,
            had_focus: false,
            drawn: HashMap::new(),
            shown: Vec::new(),
        });
        true
    }

    /// The click now being handled closed the menu when it was pressed.
    pub(crate) fn just_left_menu(&self, ctx: &egui::Context) -> bool {
        let now = ctx.input(|i| i.time);
        let left = self.native_menu.left_at;
        left.is_some_and(|at| now - at < SAME_CLICK)
    }
}

/// Draws the menu while it is open. Once per frame, from the main window.
pub(super) fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut open) = app.native_menu.open.take() else {
        return;
    };
    // The press that opened it may still be in this frame's input.
    if open.window.is_some() && ctx.input(|i| i.pointer.any_pressed()) {
        app.native_menu.left_at = Some(ctx.input(|i| i.time));
        return;
    }
    let scale = ctx.pixels_per_point();
    let builder = ViewportBuilder::default()
        .with_title(open.title())
        .with_position((open.place.min.to_vec2() / scale).to_pos2())
        .with_inner_size(open.place.size() / scale)
        .with_decorations(false)
        .with_resizable(false)
        .with_taskbar(false)
        // `win` shows it, once it is cut to size.
        .with_visible(false);
    let id = ViewportId::from_hash_of(("account menu", open.number));
    if ctx.show_viewport_immediate(id, builder, |ui, _| open.draw(app, ui)) {
        app.native_menu.open = Some(open);
    }
}

impl Open {
    /// How `win` finds the window: egui does not hand it out.
    fn title(&self) -> String {
        format!("Suigin menu {} {}", std::process::id(), self.number)
    }

    /// `false` when the menu is done.
    fn draw(&mut self, app: &mut App, ui: &mut Ui) -> bool {
        let ctx = ui.ctx().clone();
        if self.window.is_none() {
            let frame = app.frame.as_ref();
            self.window = frame.and_then(|frame| frame.show_menu(&self.title()));
            if self.window.is_none() {
                tracing::warn!("the menu could not have its own window");
                app.native_menu.inside = true;
                return false;
            }
        }
        let (inner, focused, closing, now) = ctx.input(|i| {
            let window = i.viewport();
            let focused = window.focused == Some(true);
            (window.inner_rect, focused, window.close_requested(), i.time)
        });
        let Some(inner) = inner else {
            ctx.request_repaint();
            return true;
        };
        // Seen only through the soft edge of the menu's corners.
        let area = ctx.content_rect();
        ui.painter()
            .rect_filled(area, 0.0, widgets::palette(ui).border);

        let at = (self.anchor.to_vec2() / ctx.pixels_per_point()).to_pos2() - inner.min.to_vec2();
        let mut stay = true;
        Popup::new(
            Id::unique(("account menu", self.number)),
            ctx.clone(),
            PopupAnchor::Position(at),
            ui.layer_id(),
        )
        .kind(PopupKind::Menu)
        .layout(Layout::top_down_justified(Align::Min))
        .style(menu_style)
        .open_bool(&mut stay)
        .show(|ui| {
            // Only a screen lower than the menu makes it scroll. An area has
            // less room than that by itself.
            ui.set_max_height(area.height() - 24.0);
            egui::ScrollArea::vertical()
                .max_height(area.height() - 24.0)
                .show(ui, |ui| app.account_menu(ui));
        });
        if !stay {
            // Closed by Escape: the row gets the keyboard back.
            app.focus_zone |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        }
        if self.had_focus && !focused {
            app.native_menu.left_at = Some(now);
            stay = false;
        }
        self.had_focus |= focused;
        stay &= !closing;

        if self.uncover(&ctx) {
            ctx.request_repaint();
        }
        if !stay {
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        stay
    }

    /// Cuts the window to the parts drawn. `true` while one is still settling.
    fn uncover(&mut self, ctx: &egui::Context) -> bool {
        let layers = ctx.memory(|m| m.areas().visible_layer_ids());
        let mut drawn = HashMap::new();
        let mut rects = Vec::new();
        for layer in layers {
            // The background covers the whole window. A submenu that closed is
            // still listed for a pass, with nothing in it.
            let empty = ctx.graphics(|g| g.get(layer).is_none_or(|list| list.is_empty()));
            if layer.order == Order::Background || empty {
                continue;
            }
            let passes = self.drawn.get(&layer).map_or(1, |n| (n + 1).min(SETTLED));
            drawn.insert(layer, passes);
            if passes == SETTLED
                && let Some(rect) = ctx.memory(|m| m.area_rect(layer.id))
            {
                rects.push(rect);
            }
        }
        rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
        self.drawn = drawn;
        if rects != self.shown
            && let Some(window) = &self.window
        {
            let scale = ctx.pixels_per_point();
            let radius = f32::from(theme::RADIUS_CARD.nw) * scale;
            let physical: Vec<Rect> = rects.iter().map(|r| *r * scale).collect();
            window.cut(&physical, radius);
            self.shown = rects;
        }
        self.drawn.is_empty() || self.drawn.values().any(|&n| n < SETTLED)
    }
}

/// Opens the account menu below the button `more`.
pub(super) fn button(app: &mut App, more: &egui::Response) {
    let ctx = &more.ctx;
    if more.clicked() {
        // Pressed again, it closes the menu.
        if app.native_menu.open.take().is_some() || app.just_left_menu(ctx) {
            return;
        }
        if app.open_native_menu(ctx, more.rect.left_bottom() + vec2(0.0, 2.0)) {
            return;
        }
    }
    Popup::menu(more).show(|ui| app.account_menu(ui));
}
