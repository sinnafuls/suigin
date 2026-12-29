//! The controls every screen is built from. Colours come from
//! [`theme::palette`], sizes from [`theme`].

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, accesskit::Role, vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{self, Palette, Type};
use crate::view::settings::search;

pub(crate) fn palette(ui: &Ui) -> Palette {
    theme::palette(ui.ctx())
}

/// The ring around whatever has the keyboard.
pub(crate) fn focus_ring(ui: &Ui, response: &Response, radius: CornerRadius) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(1.0),
            radius,
            Stroke::new(2.0, palette(ui).accent),
            StrokeKind::Outside,
        );
    }
}

/// An icon that takes its own space, for use in a layout.
pub(crate) fn icon(ui: &mut Ui, icon: Icon, colour: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(theme::ICON), Sense::hover());
    icons::paint(ui.painter(), icon, rect.center(), theme::ICON, colour);
    response
}

/// One line of text, cut with an ellipsis at `width`. Returns true when cut.
pub(crate) fn line(
    painter: &egui::Painter,
    at: Pos2,
    anchor: Align2,
    width: f32,
    text: &str,
    style: Type,
    colour: Color32,
) -> (bool, Rect) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), style.font(), colour);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = painter.layout_job(job);
    let rect = anchor.anchor_size(at, galley.size());
    let cut = galley.elided;
    painter.galley(rect.min, galley, colour);
    (cut, rect)
}

/// A horizontal line across the available width.
pub(crate) fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, (1.0, palette(ui).border));
}

// ------------------------------------------------------------------ buttons

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Normal,
    Primary,
    Danger,
    /// No border until hovered.
    Quiet,
}

/// `ui.add(Button::new("Save").primary().busy(saving))`
#[derive(Clone)]
#[must_use = "add it with `ui.add`"]
pub(crate) struct Button<'a> {
    text: &'a str,
    name: &'a str,
    kind: Kind,
    icon: Option<Icon>,
    trailing: Option<Icon>,
    busy: bool,
    enabled: bool,
    width: Option<f32>,
}

const PAD: f32 = 10.0;
const GAP: f32 = 6.0;

impl<'a> Button<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            name: text,
            kind: Kind::Normal,
            icon: None,
            trailing: None,
            busy: false,
            enabled: true,
            width: None,
        }
    }

    /// Only an icon. `name` is its tooltip and what a screen reader says.
    pub fn only(icon: Icon, name: &'a str) -> Self {
        let mut button = Self::new("").icon(icon).quiet();
        button.name = name;
        button
    }

    /// What a screen reader says, when the words alone do not tell.
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    pub fn kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    pub fn primary(self) -> Self {
        self.kind(Kind::Primary)
    }

    pub fn danger(self) -> Self {
        self.kind(Kind::Danger)
    }

    pub fn quiet(self) -> Self {
        self.kind(Kind::Quiet)
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// An icon after the text, such as the arrow of a menu.
    #[allow(dead_code, reason = "shared by the screens still to come")]
    pub fn trailing(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    /// Keeps its width, turns the refresh icon and ignores clicks.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// The width it will take.
    pub fn size(&self, ui: &Ui) -> Vec2 {
        if self.text.is_empty() {
            return Vec2::splat(theme::CONTROL);
        }
        let text =
            ui.painter()
                .layout_no_wrap(self.text.to_owned(), Type::Strong.font(), Color32::WHITE);
        let icons = [self.icon, self.trailing].iter().flatten().count() as f32;
        let width = self
            .width
            .unwrap_or_else(|| text.size().x.ceil() + icons * (theme::ICON + GAP) + 2.0 * PAD);
        vec2(width, theme::CONTROL)
    }

    fn draw(self, ui: &mut Ui) -> Response {
        let p = palette(ui);
        let sense = if self.busy {
            Sense::focusable_noninteractive()
        } else {
            Sense::click()
        };
        let (rect, response) = ui.allocate_exact_size(self.size(ui), sense);
        let enabled = ui.is_enabled() && !self.busy;
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, self.name));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let hot = ui
            .ctx()
            .animate_bool(response.id, enabled && response.hovered());
        let (mut fill, mut stroke, mut fore) = match self.kind {
            Kind::Normal => (p.surface, p.border, p.text),
            Kind::Primary => (p.accent, p.accent, p.on_accent),
            Kind::Danger => (p.surface, p.border, p.error),
            Kind::Quiet => (Color32::TRANSPARENT, Color32::TRANSPARENT, p.text2),
        };
        if self.kind == Kind::Primary {
            let faded = 1.0 - 0.14 * hot;
            fill = fill.gamma_multiply(faded);
            stroke = stroke.gamma_multiply(faded);
        } else {
            fill = fill.lerp_to_gamma(p.selected, hot);
        }
        if self.busy {
            fill = fill.gamma_multiply(0.7);
            stroke = stroke.gamma_multiply(0.7);
            fore = fore.gamma_multiply(0.9);
        }
        ui.painter().rect(
            rect,
            theme::RADIUS_CONTROL,
            fill,
            Stroke::new(1.0, stroke),
            StrokeKind::Inside,
        );
        focus_ring(ui, &response, theme::RADIUS_CONTROL);
        let angle = if self.busy { spin(ui) } else { 0.0 };
        let painter = ui.painter();
        if self.busy && self.icon.is_none() {
            icons::paint_turned(
                painter,
                Icon::Refresh,
                rect.center(),
                theme::ICON,
                fore,
                angle,
            );
            return response;
        }
        let text = painter.layout_no_wrap(self.text.to_owned(), Type::Strong.font(), fore);
        let mut total = text.size().x;
        let gap = if self.text.is_empty() { 0.0 } else { GAP };
        total += [self.icon, self.trailing].iter().flatten().count() as f32 * (theme::ICON + gap);
        let mut x = rect.center().x - total / 2.0;
        if let Some(icon) = self.icon {
            let (icon, angle) = if self.busy {
                (Icon::Refresh, angle)
            } else {
                (icon, 0.0)
            };
            let centre = Pos2::new(x + theme::ICON / 2.0, rect.center().y);
            icons::paint_turned(painter, icon, centre, theme::ICON, fore, angle);
            x += theme::ICON + GAP;
        }
        let width = text.size().x;
        painter.galley(
            Pos2::new(x, rect.center().y - text.size().y / 2.0),
            text,
            fore,
        );
        if let Some(icon) = self.trailing {
            let centre = Pos2::new(x + width + GAP + theme::ICON / 2.0, rect.center().y);
            icons::paint(painter, icon, centre, theme::ICON, p.text3);
        }
        response
    }
}

impl egui::Widget for Button<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let name = self.name.to_owned();
        let only = self.text.is_empty();
        let response = if self.enabled {
            self.draw(ui)
        } else {
            ui.add_enabled_ui(false, |ui| self.draw(ui)).inner
        };
        if only {
            response.on_hover_text(name)
        } else {
            response
        }
    }
}

/// The turning angle of a busy icon. Still when animations are off.
pub(crate) fn spin(ui: &Ui) -> f32 {
    if ui.style().animation_time == 0.0 {
        return 0.0;
    }
    ui.ctx().request_repaint();
    ui.input(|i| (i.time % 1.0) as f32) * std::f32::consts::TAU
}

/// A turning icon with words, for work that has no button.
pub(crate) fn working(ui: &mut Ui, words: &str) {
    ui.horizontal(|ui| {
        let colour = palette(ui).text2;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(theme::ICON), Sense::hover());
        let angle = spin(ui);
        icons::paint_turned(
            ui.painter(),
            Icon::Refresh,
            rect.center(),
            theme::ICON,
            colour,
            angle,
        );
        ui.label(Type::Body.text(words).color(colour));
    });
}

/// The bottom row of a dialog: `left` at the start, `right` at the end, in that
/// order for the eye and the Tab key. Returns the response of every button,
/// `left` first.
pub(crate) fn footer(ui: &mut Ui, left: &[Button<'_>], right: &[Button<'_>]) -> Vec<Response> {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let space = ui.spacing().item_spacing.x;
        let mut all: Vec<Response> = left.iter().map(|b| ui.add(b.clone())).collect();
        let taken: f32 = right.iter().map(|b| b.size(ui).x + space).sum();
        ui.add_space((ui.available_width() - taken + space).max(0.0));
        all.extend(right.iter().map(|b| ui.add(b.clone())));
        all
    })
    .inner
}

// ------------------------------------------------------------------- fields

/// A text field of the design: `field(ui, TextEdit::singleline(&mut text))`.
pub(crate) fn field(ui: &mut Ui, edit: egui::TextEdit<'_>) -> Response {
    let response = ui.add(
        edit.margin(egui::Margin::symmetric(9, 5))
            .min_size(vec2(0.0, theme::CONTROL)),
    );
    focus_ring(ui, &response, theme::RADIUS_CONTROL);
    response
}

/// A field with its name above it.
pub(crate) fn labelled(ui: &mut Ui, name: &str, edit: egui::TextEdit<'_>) -> Response {
    let whole = ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let colour = palette(ui).text2;
        let label = ui.label(Type::Secondary.text(name).color(colour));
        field(ui, edit).labelled_by(label.id)
    });
    search::row(ui, name, "", whole.response.rect);
    whole.inner
}

/// A closed drop-down. The menu is filled with [`menu_item`]s.
pub(crate) fn select(
    ui: &mut Ui,
    name: &str,
    current: &str,
    width: Option<f32>,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    let p = palette(ui);
    let text = ui
        .painter()
        .layout_no_wrap(current.to_owned(), Type::Strong.font(), p.text);
    let width = width.unwrap_or(text.size().x.ceil() + 2.0 * PAD + GAP + theme::ICON);
    let (rect, response) = ui.allocate_exact_size(vec2(width, theme::CONTROL), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::ComboBox, enabled, name);
        info.current_text_value = Some(current.to_owned());
        info
    });
    let fill = if response.hovered() {
        p.selected
    } else {
        p.surface
    };
    ui.painter().rect(
        rect,
        theme::RADIUS_CONTROL,
        fill,
        Stroke::new(1.0, p.border),
        StrokeKind::Inside,
    );
    focus_ring(ui, &response, theme::RADIUS_CONTROL);
    let end = rect.right() - PAD - theme::ICON;
    line(
        ui.painter(),
        Pos2::new(rect.left() + PAD, rect.center().y),
        Align2::LEFT_CENTER,
        end - rect.left() - PAD - GAP,
        current,
        Type::Strong,
        p.text,
    );
    icons::paint(
        ui.painter(),
        Icon::Down,
        Pos2::new(end + theme::ICON / 2.0, rect.center().y),
        theme::ICON,
        p.text3,
    );
    egui::Popup::menu(&response).show(|ui| {
        ui.set_width(width.max(140.0));
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, menu);
    });
    response
}

pub(crate) fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let p = palette(ui);
    let (rect, mut response) = ui.allocate_exact_size(theme::SWITCH, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *on, name));
    let how = ui.ctx().animate_bool(response.id, *on);
    let radius = CornerRadius::same(9);
    let track = p.surface.lerp_to_gamma(p.accent, how);
    let edge = p.text3.lerp_to_gamma(p.accent, how);
    ui.painter().rect(
        rect,
        radius,
        track,
        Stroke::new(1.0, edge),
        StrokeKind::Inside,
    );
    let x = egui::lerp((rect.left() + 9.0)..=(rect.right() - 9.0), how);
    let knob = p.text3.lerp_to_gamma(p.on_accent, how);
    ui.painter()
        .circle_filled(Pos2::new(x, rect.center().y), 6.0, knob);
    focus_ring(ui, &response, radius);
    response
}

fn tick(ui: &Ui, rect: Rect, on: bool) {
    let p = palette(ui);
    let (fill, edge) = if on {
        (p.accent, p.accent)
    } else {
        (Color32::TRANSPARENT, p.text3)
    };
    ui.painter().rect(
        rect,
        theme::RADIUS_CHECKBOX,
        fill,
        Stroke::new(1.0, edge),
        StrokeKind::Inside,
    );
    if on {
        icons::paint(ui.painter(), Icon::Check, rect.center(), 12.0, p.on_accent);
    }
}

/// A box painted at `centre`, for rows that handle their own clicks.
pub(crate) fn paint_checkbox(ui: &Ui, centre: Pos2, on: bool) {
    tick(
        ui,
        Rect::from_center_size(centre, Vec2::splat(theme::CHECKBOX)),
        on,
    );
}

/// A check box or radio button with its words.
#[allow(dead_code, reason = "shared by the screens still to come")]
fn choice(ui: &mut Ui, on: bool, text: &str, round: bool) -> Response {
    let p = palette(ui);
    let room = (ui.available_width() - theme::CHECKBOX - 8.0).max(40.0);
    let galley = ui
        .painter()
        .layout(text.to_owned(), Type::Body.font(), p.text, room);
    let words = if text.is_empty() {
        0.0
    } else {
        8.0 + galley.size().x
    };
    let size = vec2(theme::CHECKBOX + words, galley.size().y.max(20.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let kind = if round {
        Role::RadioButton
    } else {
        Role::CheckBox
    };
    response.widget_info(|| WidgetInfo::selected(kind, enabled, on, text));
    let mark = Rect::from_center_size(
        Pos2::new(rect.left() + theme::CHECKBOX / 2.0, rect.top() + 10.0),
        Vec2::splat(theme::CHECKBOX),
    );
    if round {
        let edge = if on { p.accent } else { p.text3 };
        ui.painter()
            .circle_stroke(mark.center(), 6.5, Stroke::new(1.0, edge));
        if on {
            ui.painter().circle_filled(mark.center(), 3.5, p.accent);
        }
    }
    let at = Pos2::new(mark.right() + 8.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, p.text);
    if response.has_focus() {
        ui.painter().rect_stroke(
            mark.expand(2.0),
            theme::RADIUS_CHECKBOX,
            Stroke::new(2.0, p.accent),
            StrokeKind::Outside,
        );
    }
    if !round {
        tick(ui, mark, on);
    }
    response
}

#[allow(dead_code, reason = "shared by the screens still to come")]
pub(crate) fn checkbox(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let mut response = choice(ui, *on, text, false);
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
}

pub(crate) fn radio<T: PartialEq>(ui: &mut Ui, value: &mut T, this: T, text: &str) -> Response {
    let mut response = choice(ui, *value == this, text, true);
    if response.clicked() && *value != this {
        *value = this;
        response.mark_changed();
    }
    response
}

// --------------------------------------------------------- tables and lists

#[derive(Clone, Copy, Debug)]
pub(crate) enum Width {
    Fixed(f32),
    /// A share of what the fixed columns leave.
    Share(f32),
}

/// Splits `row` into columns, left to right.
pub(crate) fn columns(row: Rect, widths: &[Width]) -> Vec<Rect> {
    let (mut fixed, mut shares) = (0.0, 0.0);
    for width in widths {
        match width {
            Width::Fixed(w) => fixed += w,
            Width::Share(s) => shares += s,
        }
    }
    let spare = (row.width() - fixed).max(0.0);
    let mut x = row.left();
    widths
        .iter()
        .map(|width| {
            let w = match width {
                Width::Fixed(w) => *w,
                Width::Share(s) => spare * s / shares,
            };
            let rect = Rect::from_min_size(Pos2::new(x, row.top()), vec2(w, row.height()));
            x += w;
            rect
        })
        .collect()
}

/// The column names above a table. An empty name leaves a gap; a name ending
/// its column is right-aligned when its flag is set.
pub(crate) fn table_header(ui: &mut Ui, cells: &[(&str, Width, bool)]) {
    let p = palette(ui);
    let size = vec2(ui.available_width(), theme::TABLE_HEADER);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let widths: Vec<Width> = cells.iter().map(|c| c.1).collect();
    for (cell, (name, _, right)) in columns(rect, &widths).iter().zip(cells) {
        let (at, anchor) = if *right {
            (cell.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER)
        } else {
            (cell.left_center(), Align2::LEFT_CENTER)
        };
        line(
            ui.painter(),
            at,
            anchor,
            cell.width() - 8.0,
            name,
            Type::Secondary,
            p.text3,
        );
    }
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, (1.0, p.border));
}

/// The background and bottom line of a row in a list.
pub(crate) fn row_back(ui: &Ui, rect: Rect, selected: bool, hovered: bool) {
    let p = palette(ui);
    if selected {
        ui.painter().rect_filled(rect, 0, p.selected);
    } else if hovered {
        ui.painter().rect_filled(rect, 0, p.hover);
    }
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, (1.0, p.row_line));
}

/// A clickable table row across the available width. Paint its cells with
/// [`columns`] and [`line`].
#[allow(dead_code, reason = "shared by the screens still to come")]
pub(crate) fn table_row(ui: &mut Ui, name: &str, selected: bool) -> Response {
    let size = vec2(ui.available_width(), theme::TABLE_ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, name));
    row_back(ui, rect, selected, response.hovered());
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            theme::RADIUS_CONTROL,
            Stroke::new(2.0, palette(ui).accent),
            StrokeKind::Inside,
        );
    }
    response
}

/// The underlined row of tabs above a panel.
pub(crate) fn tabs<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, all: &[(T, &str)]) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for &(tab, name) in all {
            let on = *current == tab;
            let colour = if on { p.text } else { p.text3 };
            let galley = ui
                .painter()
                .layout_no_wrap(name.to_owned(), Type::Strong.font(), colour);
            let size = vec2(galley.size().x, theme::CONTROL);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let enabled = ui.is_enabled();
            response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, name));
            let at = Pos2::new(rect.left(), rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(at, galley, colour);
            if on {
                ui.painter()
                    .hline(rect.x_range(), rect.bottom() - 1.0, (2.0, p.accent));
            }
            focus_ring(ui, &response, theme::RADIUS_CHECKBOX);
            if response.clicked() {
                *current = tab;
            }
        }
    });
}

// ----------------------------------------------------------------- settings

/// A heading and a card of [`setting_row`]s.
pub(crate) fn section(ui: &mut Ui, title: &str, rows: impl FnOnce(&mut Ui)) {
    let p = palette(ui);
    ui.add_space(10.0);
    if !title.is_empty() {
        ui.label(Type::Strong.text(title));
        ui.add_space(4.0);
    }
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            rows(ui);
        });
}

/// A name, what it means and its control on the right. The control gets the
/// id of the name, for `labelled_by`.
pub(crate) fn setting_row(
    ui: &mut Ui,
    title: &str,
    about: &str,
    control: impl FnOnce(&mut Ui, egui::Id),
) {
    let p = palette(ui);
    let top = ui.cursor().top();
    // Lines between the rows of a card.
    if top > ui.min_rect().top() + 1.0 {
        ui.painter()
            .hline(ui.max_rect().x_range(), top, (1.0, p.row_line));
    }
    let whole = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(theme::SETTINGS_ROW - 12.0);
                // Right-aligned with last frame's width, so that Tab goes
                // through the controls from left to right.
                let id = ui.make_persistent_id(("setting", title));
                let known: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(80.0);
                let room = (ui.available_width() - known - 16.0).max(80.0);
                let tall = |words: &str, style: Type| {
                    let font = style.font();
                    let galley = ui.painter().layout(words.to_owned(), font, p.text, room);
                    galley.rows.len() as f32 * style.line_height()
                };
                let mut height = tall(title, Type::Body);
                if !about.is_empty() {
                    height += tall(about, Type::Secondary);
                }
                let label = ui
                    .allocate_ui_with_layout(
                        vec2(room, height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(room);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let label = ui.add(egui::Label::new(Type::Body.text(title)).wrap());
                            if !about.is_empty() {
                                let text = Type::Secondary.text(about).color(p.text3);
                                ui.add(egui::Label::new(text).wrap());
                            }
                            label.id
                        },
                    )
                    .inner;
                ui.add_space((ui.available_width() - known).max(0.0));
                let used = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        control(ui, label);
                    })
                    .response
                    .rect
                    .width();
                if (used - known).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(id, used));
                    ui.ctx().request_discard("setting width");
                }
            });
        });
    search::row(ui, title, about, whole.response.rect);
}

// ------------------------------------------------------------------- status

/// What a colour means. Always shown with words and an icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Plain,
    Muted,
    Success,
    Warning,
    Error,
}

impl Tone {
    pub fn colour(self, p: Palette) -> Color32 {
        match self {
            Self::Plain => p.text2,
            Self::Muted => p.text3,
            Self::Success => p.success,
            Self::Warning => p.warning,
            Self::Error => p.error,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub icon: Icon,
    pub words: String,
    pub tone: Tone,
}

impl Status {
    pub fn new(icon: Icon, words: impl Into<String>, tone: Tone) -> Self {
        Self {
            icon,
            words: words.into(),
            tone,
        }
    }

    /// Paints it from the left of `cell`. Returns true when the words were cut.
    pub fn paint(&self, ui: &Ui, cell: Rect) -> bool {
        let colour = self.tone.colour(palette(ui));
        let centre = Pos2::new(cell.left() + 7.0, cell.center().y);
        icons::paint(ui.painter(), self.icon, centre, 14.0, colour);
        line(
            ui.painter(),
            Pos2::new(cell.left() + 19.0, cell.center().y),
            Align2::LEFT_CENTER,
            cell.width() - 21.0,
            &self.words,
            Type::Body,
            colour,
        )
        .0
    }

    pub fn show(&self, ui: &mut Ui) -> Response {
        let colour = self.tone.colour(palette(ui));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            icon(ui, self.icon, colour);
            ui.label(Type::Body.text(&self.words).color(colour));
        })
        .response
    }
}

// ------------------------------------------------------------------ notices

/// A boxed message with its actions on the right. Returns true when dismissed.
pub(crate) fn notice(
    ui: &mut Ui,
    tone: Tone,
    title: &str,
    body: &str,
    dismiss: bool,
    actions: impl FnOnce(&mut Ui),
) -> bool {
    let p = palette(ui);
    let mut dismissed = false;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (mark, colour) = match tone {
                    Tone::Error => (Icon::Error, p.error),
                    Tone::Warning => (Icon::Warn, p.warning),
                    Tone::Success => (Icon::OkCircle, p.success),
                    Tone::Plain | Tone::Muted => (Icon::Info, p.text2),
                };
                icon(ui, mark, colour);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if dismiss {
                        dismissed = ui.add(Button::only(Icon::Close, "Dismiss")).clicked();
                    }
                    actions(ui);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(egui::Label::new(Type::Strong.text(title)).wrap());
                        if !body.is_empty() {
                            let text = Type::Body.text(body).color(p.text3);
                            ui.add(egui::Label::new(text).wrap());
                        }
                    });
                });
            });
        });
    dismissed
}

// ------------------------------------------------------------------ dialogs

/// A modal of the given width. Fill it starting with [`dialog_title`].
pub(crate) fn dialog<T>(
    ctx: &egui::Context,
    width: f32,
    content: impl FnOnce(&mut Ui) -> T,
) -> egui::ModalResponse<T> {
    let p = theme::palette(ctx);
    let frame = egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_DIALOG)
        .inner_margin(egui::Margin::same(20));
    egui::Modal::new(egui::Id::unique("dialog"))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(153))
        .show(ctx, |ui| {
            let screen = ui.ctx().content_rect().size();
            ui.set_width(width.min(screen.x - 64.0));
            ui.spacing_mut().item_spacing.y = 10.0;
            let tallest = (screen.y - 80.0).max(200.0);
            egui::ScrollArea::vertical()
                .max_height(tallest)
                // Otherwise a step taller than the one before it is cut off.
                .min_scrolled_height(tallest)
                .show(ui, content)
                .inner
        })
}

pub(crate) fn dialog_title(ui: &mut Ui, title: &str) {
    ui.add(egui::Label::new(Type::Dialog.text(title)).wrap());
}

/// A paragraph in the second text colour.
pub(crate) fn text(ui: &mut Ui, words: &str) -> Response {
    let colour = palette(ui).text2;
    ui.add(egui::Label::new(Type::Body.text(words).color(colour)).wrap())
}

/// A line in the third text colour, for hints.
pub(crate) fn hint(ui: &mut Ui, words: &str) -> Response {
    let colour = palette(ui).text3;
    ui.add(egui::Label::new(Type::Secondary.text(words).color(colour)).wrap())
}

/// An icon with a wrapped sentence, both in the colour of `tone`.
pub(crate) fn remark(ui: &mut Ui, mark: Icon, tone: Tone, words: &str) {
    let colour = tone.colour(palette(ui));
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        icon(ui, mark, colour);
        ui.add(egui::Label::new(Type::Body.text(words).color(colour)).wrap());
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RiskAnswer {
    KeepOff,
    Accept,
}

/// The layout of every risk notice, inside a [`dialog`]. "Keep it off" is the
/// filled button and gets the keyboard when `focus` is set.
pub(crate) fn risk_notice(
    ui: &mut Ui,
    title: &str,
    what: &str,
    risks: &[&str],
    accept: &str,
    focus: bool,
) -> Option<RiskAnswer> {
    let p = palette(ui);
    ui.horizontal_top(|ui| {
        icon(ui, Icon::Warn, p.warning);
        ui.add(egui::Label::new(Type::Dialog.text(title)).wrap());
    });
    ui.label(Type::Page.text("What it does").size(13.0));
    text(ui, what);
    ui.label(Type::Page.text("What can go wrong").size(13.0));
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for risk in risks {
            ui.horizontal_top(|ui| {
                ui.add_space(4.0);
                let (dot, _) = ui.allocate_exact_size(vec2(6.0, 18.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 2.0, p.text2);
                text(ui, risk);
            });
        }
    });
    let answers = footer(
        ui,
        &[],
        &[Button::new("Keep it off").primary(), Button::new(accept)],
    );
    if focus {
        answers[0].request_focus();
    }
    if answers[0].clicked() {
        Some(RiskAnswer::KeepOff)
    } else if answers[1].clicked() {
        Some(RiskAnswer::Accept)
    } else {
        None
    }
}

// -------------------------------------------------------------------- menus

/// One line of a menu.
#[derive(Clone, Copy)]
pub(crate) struct Item<'a> {
    pub icon: Option<Icon>,
    pub text: &'a str,
    /// The shortcut, or an arrow for a submenu.
    pub end: &'a str,
    pub submenu: bool,
    pub danger: bool,
    pub enabled: bool,
}

impl<'a> Item<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            icon: None,
            text,
            end: "",
            submenu: false,
            danger: false,
            enabled: true,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn end(mut self, end: &'a str) -> Self {
        self.end = end;
        self
    }

    pub fn submenu(mut self) -> Self {
        self.submenu = true;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

pub(crate) fn menu_item(ui: &mut Ui, item: Item<'_>) -> Response {
    ui.add_enabled_ui(item.enabled, |ui| {
        let p = palette(ui);
        let measure = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), Type::Body.font(), p.text)
                .size()
                .x
        };
        let least = 40.0 + measure(item.text) + measure(item.end) + 24.0;
        let size = vec2(ui.available_width().max(least), theme::CONTROL);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, item.text));
        if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect, theme::RADIUS_CONTROL, p.selected);
        }
        let colour = if item.danger { p.error } else { p.text };
        let y = rect.center().y;
        if let Some(icon) = item.icon {
            let centre = Pos2::new(rect.left() + 16.0, y);
            icons::paint(ui.painter(), icon, centre, 14.0, colour);
        }
        ui.painter().text(
            Pos2::new(rect.left() + 30.0, y),
            Align2::LEFT_CENTER,
            item.text,
            Type::Body.font(),
            colour,
        );
        let end = Pos2::new(rect.right() - 8.0, y);
        if item.submenu {
            icons::paint(
                ui.painter(),
                Icon::Right,
                end - vec2(6.0, 0.0),
                14.0,
                p.text3,
            );
        } else {
            ui.painter().text(
                end,
                Align2::RIGHT_CENTER,
                item.end,
                Type::Secondary.font(),
                p.text3,
            );
        }
        response
    })
    .inner
}

// -------------------------------------------------------------------- faces

/// The two textures of an account picture: in colour, and grey for offline.
pub(crate) struct Face {
    pub colour: egui::TextureHandle,
    pub grey: egui::TextureHandle,
}

/// An account picture in `rect`, or its initial while there is none. Offline
/// accounts are grey at half opacity.
pub(crate) fn face(
    ui: &Ui,
    rect: Rect,
    picture: Option<&Face>,
    name: &str,
    offline: bool,
    radius: CornerRadius,
) {
    let p = palette(ui);
    let opacity = if offline { 0.5 } else { 1.0 };
    ui.painter()
        .rect_filled(rect, radius, p.raised.gamma_multiply(opacity));
    if let Some(picture) = picture {
        let texture = if offline {
            &picture.grey
        } else {
            &picture.colour
        };
        egui::Image::new((texture.id(), rect.size()))
            .corner_radius(radius)
            .tint(Color32::WHITE.gamma_multiply(opacity))
            .paint_at(ui, rect);
        return;
    }
    let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let size = (rect.height() * 0.5).max(10.0);
    let mut font = Type::Strong.font();
    font.size = size;
    let colour = if offline { p.text3 } else { p.text };
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, initial, font, colour);
}
