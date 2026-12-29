//! The account table and the grid of faces. Only the lines on screen are laid
//! out.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    accesskit::Role, vec2,
};
use ram_core::instance::ConnectionState;
use ram_core::roblox::PresenceKind;
use ram_core::{AccountId, LaunchStage, SessionHealth};
use time::OffsetDateTime;

use crate::account_list::{DropTarget, Row, ViewSort, aged, rows, shown_name};
use crate::app::{App, Zone};
use crate::icons::{self, Icon};
use crate::protect;
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Status, Tone, Width};

struct Dragged(Vec<AccountId>);

const PAD: f32 = 16.0;
const GAP: f32 = 12.0;
const TILE: egui::Vec2 = vec2(104.0, 144.0);

/// One line of the list: a group header, an account or a row of faces.
enum Line {
    Group {
        raw: String,
        name: String,
        count: usize,
        collapsed: bool,
    },
    Account(usize),
    Faces(Vec<usize>),
}

impl Line {
    fn height(&self) -> f32 {
        match self {
            Self::Group { .. } => theme::GROUP_ROW,
            Self::Account(_) => theme::ACCOUNT_ROW,
            Self::Faces(_) => TILE.y,
        }
    }
}

impl App {
    pub(crate) fn rows(&self) -> Vec<Row> {
        rows(
            &self.accounts,
            &self.search,
            &self.collapsed,
            self.settings.general.show_groups,
            self.sort,
        )
    }

    /// Shown accounts from top to bottom.
    pub(crate) fn visible(&self) -> Vec<AccountId> {
        self.rows()
            .iter()
            .filter_map(|row| match row {
                Row::Account(at) => Some(self.accounts[*at].id),
                Row::Group { .. } => None,
            })
            .collect()
    }

    /// What an account is doing.
    pub(crate) fn activity(&self, at: usize) -> Status {
        let account = &self.accounts[at];
        let game = |place: Option<ram_core::PlaceId>| {
            place.and_then(|place| self.game_name(place).map(str::to_owned))
        };
        if let Some(stage) = self.stages.get(&account.id) {
            return match stage {
                LaunchStage::Queued => Status::new(Icon::Clock, "Queued", Tone::Plain),
                LaunchStage::Waiting { .. } => Status::new(Icon::Clock, "Waiting", Tone::Plain),
                _ => Status::new(Icon::Refresh, "Starting", Tone::Plain),
            };
        }
        if let Some(instance) = self.instances.get(&account.id) {
            match &instance.connection {
                ConnectionState::Starting | ConnectionState::Joining => {
                    return Status::new(Icon::Refresh, "Joining", Tone::Plain);
                }
                ConnectionState::InGame => {
                    let name = game(instance.place).unwrap_or_else(|| "In game".to_owned());
                    return Status::new(Icon::Play, name, Tone::Success);
                }
                ConnectionState::Disconnected { .. } => {
                    return Status::new(Icon::Warn, "Disconnected", Tone::Warning);
                }
                ConnectionState::Home => {
                    return Status::new(Icon::Home, "At home screen", Tone::Plain);
                }
                ConnectionState::Exited { .. } => {}
            }
        }
        match self.presence.get(&account.user_id) {
            Some(presence) => match presence.kind {
                PresenceKind::Online => Status::new(Icon::Dot, "Online", Tone::Plain),
                PresenceKind::InGame => {
                    let name = game(presence.place)
                        .or_else(|| presence.last_location.clone())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| "In game".to_owned());
                    Status::new(Icon::Play, name, Tone::Success)
                }
                PresenceKind::InStudio => Status::new(Icon::Studio, "In Studio", Tone::Plain),
                PresenceKind::Offline => Status::new(Icon::Ring, "Offline", Tone::Muted),
            },
            None => Status::new(Icon::Unknown, "Not known", Tone::Muted),
        }
    }

    pub(crate) fn sign_in(&self, id: AccountId) -> Status {
        if let Some(status) = self.state_status(id) {
            return status;
        }
        match self.health.get(&id).copied().unwrap_or_default() {
            SessionHealth::Unknown => Status::new(Icon::Unknown, "Not checked", Tone::Muted),
            SessionHealth::Healthy => Status::new(Icon::OkCircle, "Healthy", Tone::Muted),
            SessionHealth::Stale => Status::new(Icon::Clock, "Stale", Tone::Warning),
            SessionHealth::Expired => Status::new(Icon::Error, "Expired", Tone::Error),
            SessionHealth::Moderated => Status::new(Icon::Ban, "Restricted", Tone::Error),
        }
    }

    pub(crate) fn is_offline(&self, at: usize) -> bool {
        let account = &self.accounts[at];
        !self.instances.contains_key(&account.id)
            && self
                .presence
                .get(&account.user_id)
                .is_none_or(|p| p.kind == PresenceKind::Offline)
    }
}

fn used_text(account: &ram_core::Account, now: OffsetDateTime) -> String {
    let Some(at) = account.last_used else {
        return "Never".to_owned();
    };
    let ago = now - at;
    match (ago.whole_minutes(), ago.whole_hours(), ago.whole_days()) {
        (..2, ..) => "Now".to_owned(),
        (minutes @ ..60, ..) => format!("{minutes} min"),
        (_, hours @ ..24, _) => format!("{hours} h"),
        (.., days) => format!("{days} d"),
    }
}

fn empty_state(app: &mut App, ui: &mut Ui) {
    ui.add_space(64.0);
    ui.vertical_centered(|ui| {
        ui.label(Type::Dialog.text("No accounts yet"));
        widgets::text(
            ui,
            "Add one with Quick Log In, or bring over your accounts from the original app.",
        );
        ui.add_space(8.0);
        let add = Button::new("Add with Quick Log In").primary().width(280.0);
        if ui.add(add).clicked() {
            app.open_add_account();
        }
        let import = Button::new("Import from the original app\u{2026}").width(280.0);
        if ui.add(import).clicked() {
            app.open_import();
        }
    });
}

/// The column widths, with the gap inside each. The names say which are there.
fn table_columns(app: &App) -> Vec<(&'static str, Width, bool)> {
    let general = &app.settings.general;
    let mut columns = vec![
        ("", Width::Fixed(16.0 + GAP), false),
        ("Account", Width::Share(2.3), false),
    ];
    if !general.hide_usernames && !app.narrow {
        columns.push(("Display name", Width::Share(1.0), false));
    }
    if general.show_presence || !app.instances.is_empty() || !app.stages.is_empty() {
        columns.push(("Activity", Width::Share(1.5), false));
    }
    columns.push(("Sign-in", Width::Share(1.15), false));
    columns.push(("Used", Width::Fixed(64.0), true));
    columns
}

fn header(ui: &mut Ui, columns: &[(&'static str, Width, bool)]) {
    let p = widgets::palette(ui);
    let size = vec2(ui.available_width(), theme::TABLE_HEADER);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 0, p.surface);
    let widths: Vec<Width> = columns.iter().map(|c| c.1).collect();
    let inner = rect.shrink2(vec2(PAD, 0.0));
    for (cell, &(name, _, right)) in widgets::columns(inner, &widths).iter().zip(columns) {
        let (at, anchor) = if right {
            (cell.right_center(), Align2::RIGHT_CENTER)
        } else {
            (cell.left_center(), Align2::LEFT_CENTER)
        };
        widgets::line(
            ui.painter(),
            at,
            anchor,
            cell.width() - GAP,
            name,
            Type::Secondary,
            p.text3,
        );
    }
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, (1.0, p.border));
}

fn lines(app: &App, rows: Vec<Row>, width: f32) -> Vec<Line> {
    let across = ((width - 2.0 * PAD) / TILE.x).floor().max(1.0) as usize;
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        match row {
            Row::Group {
                raw,
                name,
                count,
                collapsed,
            } => lines.push(Line::Group {
                raw,
                name,
                count,
                collapsed,
            }),
            Row::Account(at) if app.grid => match lines.last_mut() {
                Some(Line::Faces(faces)) if faces.len() < across => faces.push(at),
                _ => lines.push(Line::Faces(vec![at])),
            },
            Row::Account(at) => lines.push(Line::Account(at)),
        }
    }
    lines
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    app.row_focused = false;
    if app.accounts.is_empty() {
        empty_state(app, ui);
        return;
    }
    let rows = app.rows();
    app.rows_shown = rows.len();
    if rows.is_empty() {
        ui.add_space(64.0);
        ui.vertical_centered(|ui| {
            widgets::text(
                ui,
                &format!("No account matches \u{201c}{}\u{201d}.", app.search.trim()),
            );
            if ui.add(Button::new("Clear the filter")).clicked() {
                app.search.clear();
            }
        });
        return;
    }

    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let columns = table_columns(app);
    if !app.grid {
        header(ui, &columns);
    }
    let widths: Vec<Width> = columns.iter().map(|c| c.1).collect();
    let lines = lines(app, rows, ui.available_width());
    let mut tops = Vec::with_capacity(lines.len() + 1);
    let mut total = 0.0;
    for line in &lines {
        tops.push(total);
        total += line.height();
    }
    tops.push(total);

    let height = ui.available_height();
    let mut area = egui::ScrollArea::vertical()
        .id_salt("accounts")
        .auto_shrink(false)
        // Dragging moves accounts, so it must not also scroll.
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..egui::scroll_area::ScrollSource::ALL
        });
    let wants_cursor = std::mem::take(&mut app.scroll_to_cursor);
    let focus_list = app.zone == Zone::List && std::mem::take(&mut app.focus_zone);
    if let Some(offset) = app.scroll_to {
        area = area.vertical_scroll_offset(offset);
    } else if (wants_cursor || focus_list)
        && let Some(cursor) = app.selection.cursor
        && let Some(at) = lines.iter().position(|line| match line {
            Line::Account(i) => app.accounts[*i].id == cursor,
            Line::Faces(faces) => faces.iter().any(|&i| app.accounts[i].id == cursor),
            Line::Group { .. } => false,
        })
    {
        let offset = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id("accounts"))
            .map_or(0.0, |s| s.clamped_offset().y);
        if tops[at] < offset {
            area = area.vertical_scroll_offset(tops[at]);
        } else if tops[at + 1] > offset + height {
            area = area.vertical_scroll_offset(tops[at + 1] - height);
        }
    }

    let mut toggled = None;
    let mut dropped: Option<(Arc<Dragged>, DropTarget)> = None;
    // The group a drag would land in, and where each group header is.
    let mut target_group = None;
    let mut headers: Vec<(String, Rect)> = Vec::new();
    area.show_viewport(ui, |ui, view| {
        let width = ui.available_width();
        ui.set_height(total);
        let origin = ui.max_rect().min;
        let dragging = egui::DragAndDrop::has_payload_of_type::<Dragged>(ui.ctx());
        if dragging && let Some(pointer) = ui.ctx().pointer_interact_pos() {
            let clip = ui.clip_rect();
            if pointer.y < clip.top() + theme::ACCOUNT_ROW {
                ui.scroll_with_delta(vec2(0.0, 8.0));
                ui.ctx().request_repaint();
            } else if pointer.y > clip.bottom() - theme::ACCOUNT_ROW {
                ui.scroll_with_delta(vec2(0.0, -8.0));
                ui.ctx().request_repaint();
            }
        }
        let first = tops
            .partition_point(|&top| top <= view.min.y)
            .saturating_sub(1);
        for (at, line) in lines.iter().enumerate().skip(first) {
            if tops[at] > view.max.y {
                break;
            }
            let rect =
                Rect::from_min_size(origin + vec2(0.0, tops[at]), vec2(width, line.height()));
            match line {
                Line::Group {
                    raw,
                    name,
                    count,
                    collapsed,
                } => {
                    let response = group_row(ui, rect, raw, name, *count, *collapsed);
                    headers.push((raw.clone(), rect));
                    if response.clicked() {
                        toggled = Some(raw.clone());
                    }
                    if response.dnd_hover_payload::<Dragged>().is_some() {
                        target_group = Some(raw.clone());
                    }
                    if let Some(payload) = response.dnd_release_payload::<Dragged>() {
                        dropped = Some((payload, DropTarget::Group(raw.clone())));
                    }
                }
                Line::Account(index) => {
                    let response = account_row(app, ui, rect, &widths, &columns, *index);
                    interact(
                        app,
                        ui,
                        &response,
                        *index,
                        false,
                        &mut dropped,
                        &mut target_group,
                    );
                }
                Line::Faces(faces) => {
                    let mut x = rect.left() + PAD;
                    for &index in faces {
                        let tile = Rect::from_min_size(Pos2::new(x, rect.top()), TILE);
                        let response = face_tile(app, ui, tile.shrink(4.0), index);
                        interact(
                            app,
                            ui,
                            &response,
                            index,
                            true,
                            &mut dropped,
                            &mut target_group,
                        );
                        x += TILE.x;
                    }
                }
            }
        }
        if dragging && let Some(group) = &target_group {
            let accent = widgets::palette(ui).accent;
            for (_, rect) in headers.iter().filter(|(raw, _)| raw == group) {
                ui.painter().rect_stroke(
                    *rect,
                    theme::RADIUS_CHECKBOX,
                    Stroke::new(1.0, accent),
                    StrokeKind::Inside,
                );
            }
        }
    });
    if focus_list && app.selection.cursor.is_none() {
        let first = app.visible().first().copied();
        if let Some(id) = first {
            app.selection.set(id);
            app.focus_zone = true;
        }
    }
    if let Some(group) = toggled
        && !app.collapsed.remove(&group)
    {
        app.collapsed.insert(group);
    }
    if let Some((payload, target)) = dropped {
        app.drop_on(&payload.0, &target);
    }
}

fn group_row(
    ui: &mut Ui,
    rect: Rect,
    raw: &str,
    name: &str,
    count: usize,
    collapsed: bool,
) -> egui::Response {
    let p = widgets::palette(ui);
    let id = ui.scope_id().with(("group", raw));
    let response = ui.interact(rect, id, Sense::click());
    let label = format!(
        "{name} ({count}){}",
        if collapsed { ", collapsed" } else { "" }
    );
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    widgets::row_back(ui, rect, false, response.hovered());
    widgets::focus_ring(ui, &response, theme::RADIUS_CHECKBOX);
    let y = rect.center().y;
    let chevron = if collapsed { Icon::Right } else { Icon::Down };
    let at = Pos2::new(rect.left() + PAD + 8.0, y);
    icons::paint(ui.painter(), chevron, at, 14.0, p.text2);
    let mut font = Type::Strong.font();
    font.size = 12.0;
    let title = ui.painter().layout_no_wrap(name.to_owned(), font, p.text2);
    let at = Pos2::new(rect.left() + PAD + 28.0, y - title.size().y / 2.0);
    let end = at.x + title.size().x;
    ui.painter().galley(at, title, p.text2);
    ui.painter().text(
        Pos2::new(end + 12.0, y),
        Align2::LEFT_CENTER,
        count.to_string(),
        Type::Secondary.font(),
        p.text3,
    );
    response
}

/// Alias first, then the username; without an alias the username takes its
/// place.
fn names(app: &App, at: usize) -> (String, String) {
    let account = &app.accounts[at];
    let hide = app.settings.general.hide_usernames;
    let main = shown_name(account, hide, at + 1);
    let sub = if hide || main == account.username {
        String::new()
    } else {
        account.username.clone()
    };
    (main, sub)
}

fn account_row(
    app: &mut App,
    ui: &mut Ui,
    rect: Rect,
    widths: &[Width],
    columns: &[(&'static str, Width, bool)],
    at: usize,
) -> egui::Response {
    let p = widgets::palette(ui);
    let account = &app.accounts[at];
    let id = account.id;
    let selected = app.selection.contains(id);
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());
    widgets::row_back(ui, rect, selected, response.hovered());

    let now = OffsetDateTime::now_utc();
    let hide = app.settings.general.hide_usernames;
    let (main, sub) = names(app, at);
    let display = if hide {
        String::new()
    } else {
        account.display_name.clone().unwrap_or_default()
    };
    let idle = aged(account, app.settings.general.aging_days, now);
    let activity = app.activity(at);
    let sign_in = app.sign_in(id);
    let used = used_text(account, now);
    let offline = app.is_offline(at);

    let mut spoken = vec![main.clone()];
    if !sub.is_empty() {
        spoken.push(format!("Username: {sub}"));
    }
    if !display.is_empty() {
        spoken.push(format!("Display name: {display}"));
    }
    if account.protected {
        spoken.push("Protected".to_owned());
    }
    spoken.push(format!("Sign-in: {}", sign_in.words));
    let reason = app.state_reason(id).map(str::to_owned);
    spoken.extend(reason.clone());
    spoken.push(format!("Presence: {}", activity.words));
    spoken.push(format!("Last used: {used}"));
    let spoken = spoken.join(", ");

    let inner = rect.shrink2(vec2(PAD, 0.0));
    let mut cut = false;
    for (cell, &(column, _, _)) in widgets::columns(inner, widths).iter().zip(columns) {
        let cell = cell.with_max_x(cell.right() - GAP);
        let y = cell.center().y;
        let painter = ui.painter();
        match column {
            "Account" => {
                let face = Rect::from_center_size(
                    Pos2::new(cell.left() + theme::FACE_ROW / 2.0, y),
                    egui::Vec2::splat(theme::FACE_ROW),
                );
                widgets::face(
                    ui,
                    face,
                    app.face(account.user_id),
                    &main,
                    offline,
                    CornerRadius::same(5),
                );
                let left = face.right() + 8.0;
                let mut cell = cell;
                if account.protected {
                    let area = Rect::from_center_size(
                        Pos2::new(cell.right() - 7.0, y),
                        egui::Vec2::splat(14.0),
                    );
                    protect::badge(ui, area, &main);
                    cell.max.x -= 18.0;
                }
                let room = cell.right() - left;
                let (short, name) = widgets::line(
                    ui.painter(),
                    Pos2::new(left, y),
                    Align2::LEFT_CENTER,
                    room,
                    &main,
                    Type::Strong,
                    p.text,
                );
                cut |= short;
                let room = cell.right() - name.right() - 6.0;
                if !sub.is_empty() && room > 16.0 {
                    cut |= widgets::line(
                        ui.painter(),
                        Pos2::new(name.right() + 6.0, y),
                        Align2::LEFT_CENTER,
                        room,
                        &sub,
                        Type::Body,
                        p.text3,
                    )
                    .0;
                }
            }
            "Display name" => {
                cut |= widgets::line(
                    painter,
                    cell.left_center(),
                    Align2::LEFT_CENTER,
                    cell.width(),
                    &display,
                    Type::Body,
                    p.text3,
                )
                .0;
            }
            "Activity" => cut |= activity.paint(ui, cell),
            "Sign-in" => cut |= sign_in.paint(ui, cell),
            "Used" => {
                let right = cell.right() + GAP;
                let (_, text) = widgets::line(
                    painter,
                    Pos2::new(right, y),
                    Align2::RIGHT_CENTER,
                    cell.width() + GAP,
                    &used,
                    Type::Body,
                    p.text3,
                );
                if idle.is_some() {
                    let at = Pos2::new(text.left() - 10.0, y);
                    icons::paint(ui.painter(), Icon::Clock, at, 14.0, p.warning);
                }
            }
            _ => {
                let centre = Pos2::new(cell.left() + 7.0, y);
                widgets::paint_checkbox(ui, centre, selected);
                // Clickable, but not a stop for the Tab key.
                let area = Rect::from_center_size(centre, vec2(22.0, rect.height()));
                let tick = ui.interact(area, ui.scope_id().with((id, "tick")), Sense::CLICK);
                let name = format!("Select {main}");
                tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, selected, &name));
                if tick.clicked() {
                    let visible = app.visible();
                    app.selection.click(id, true, false, &visible);
                }
            }
        }
    }
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &spoken));
    let mut hover = Vec::new();
    if cut {
        hover.push(spoken.replace(", ", "\n"));
    }
    if !cut {
        hover.extend(reason);
    }
    if let Some(days) = idle {
        hover.push(format!("Not used for {days} days"));
    }
    if hover.is_empty() {
        response
    } else {
        response.on_hover_text(hover.join("\n"))
    }
}

fn face_tile(app: &mut App, ui: &mut Ui, rect: Rect, at: usize) -> egui::Response {
    let p = widgets::palette(ui);
    let id = app.accounts[at].id;
    let selected = app.selection.contains(id);
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());
    if selected {
        ui.painter()
            .rect_filled(rect, theme::RADIUS_CARD, p.selected);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, theme::RADIUS_CARD, p.hover);
    }
    let (main, _) = names(app, at);
    let face = Rect::from_min_size(
        Pos2::new(rect.center().x - theme::FACE_TILE / 2.0, rect.top() + 4.0),
        egui::Vec2::splat(theme::FACE_TILE),
    );
    widgets::face(
        ui,
        face,
        app.face(app.accounts[at].user_id),
        &main,
        app.is_offline(at),
        theme::RADIUS_DIALOG,
    );
    let (cut, _) = widgets::line(
        ui.painter(),
        Pos2::new(rect.center().x, face.bottom() + 14.0),
        Align2::CENTER_CENTER,
        rect.width() - 4.0,
        &main,
        Type::Strong,
        p.text,
    );
    // The worse of the two: a sign-in problem beats what it is doing.
    let sign_in = app.sign_in(id);
    let status = if matches!(sign_in.tone, Tone::Error | Tone::Warning) {
        sign_in
    } else {
        app.activity(at)
    };
    let text = ui.painter().layout_no_wrap(
        status.words.clone(),
        Type::Body.font(),
        status.tone.colour(p),
    );
    let width = (text.size().x + 22.0).min(rect.width());
    let cell = Rect::from_min_size(
        Pos2::new(rect.center().x - width / 2.0, face.bottom() + 23.0),
        vec2(width, 18.0),
    );
    let short = status.paint(ui, cell);
    let mut spoken = format!("{main}, {}", status.words);
    if app.accounts[at].protected {
        let corner = Rect::from_center_size(face.right_top(), egui::Vec2::splat(18.0));
        ui.painter()
            .rect_filled(corner, theme::RADIUS_CONTROL, p.surface);
        protect::badge(ui, corner, &main);
        spoken.push_str(", Protected");
    }
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &spoken));
    if cut || short {
        response.on_hover_text(spoken)
    } else {
        response
    }
}

/// Selecting, the menu and dragging, for a row or a tile.
fn interact(
    app: &mut App,
    ui: &mut Ui,
    response: &egui::Response,
    at: usize,
    sideways: bool,
    dropped: &mut Option<(Arc<Dragged>, DropTarget)>,
    target_group: &mut Option<String>,
) {
    let p = widgets::palette(ui);
    let id = app.accounts[at].id;
    let rect = response.rect;
    let cursor = app.selection.cursor == Some(id);
    if cursor && app.zone == Zone::List && std::mem::take(&mut app.focus_zone) {
        response.request_focus();
    }
    if response.has_focus() {
        app.row_focused = true;
        // The arrows move the selection, not egui's focus.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    vertical_arrows: true,
                    horizontal_arrows: true,
                    ..Default::default()
                },
            );
        });
        ui.painter().rect_stroke(
            rect,
            theme::RADIUS_CONTROL,
            Stroke::new(2.0, p.accent),
            StrokeKind::Inside,
        );
    }
    if response.clicked() {
        response.request_focus();
        app.zone = Zone::List;
        let modifiers = ui.input(|i| i.modifiers);
        let visible = app.visible();
        app.selection
            .click(id, modifiers.command, modifiers.shift, &visible);
    }
    if response.double_clicked() {
        if !app.settings.general.double_click_launch {
            app.edit_alias();
        } else if ui.input(|i| i.modifiers.is_none()) {
            // With Ctrl or Shift the clicks were choosing, not launching.
            app.launch_selected();
        }
    }
    if response.secondary_clicked() {
        app.row_menu = false;
        if !app.selection.contains(id) {
            app.selection.set(id);
        }
        let at = ui.ctx().pointer_interact_pos();
        if at.is_some_and(|at| app.open_native_menu(ui.ctx(), at)) {
            return;
        }
    }
    if app.row_menu && cursor && app.open_native_menu(ui.ctx(), rect.left_bottom()) {
        app.row_menu = false;
    }
    if app.row_menu && cursor {
        let mut open = true;
        egui::Popup::menu(response)
            .open_bool(&mut open)
            .show(|ui| app.account_menu(ui));
        app.row_menu = open;
        // Closed by Escape: the row gets the keyboard back.
        app.focus_zone |= !open && ui.input(|i| i.key_pressed(egui::Key::Escape));
    } else {
        egui::Popup::context_menu(response).show(|ui| app.account_menu(ui));
    }

    if app.sort != ViewSort::Manual {
        return;
    }
    if response.drag_started() {
        if !app.selection.contains(id) {
            app.selection.set(id);
        }
        response.dnd_set_drag_payload(Dragged(app.selected()));
    }
    let after = ui.ctx().pointer_interact_pos().is_some_and(|p| {
        if sideways {
            p.x > rect.center().x
        } else {
            p.y > rect.center().y
        }
    });
    if response.dnd_hover_payload::<Dragged>().is_some() {
        *target_group = Some(app.accounts[at].group.clone());
        let line = Stroke::new(2.0, p.accent);
        if sideways {
            let x = if after { rect.right() } else { rect.left() };
            ui.painter().vline(x, rect.y_range(), line);
        } else {
            let y = if after { rect.bottom() } else { rect.top() };
            ui.painter().hline(rect.x_range(), y, line);
        }
    }
    if let Some(payload) = response.dnd_release_payload::<Dragged>() {
        *dropped = Some((payload, DropTarget::Beside { id, after }));
    }
}
