//! The account table. Only the rows on screen are laid out.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontId, Pos2, Rect, Sense, Stroke, TextStyle,
    accesskit::Role,
    text::{LayoutJob, TextWrapping},
};
use ram_core::roblox::PresenceKind;
use ram_core::{AccountId, SessionHealth};
use time::OffsetDateTime;

use crate::account_list::{DropTarget, Row, ViewSort, aged, last_used_text, rows, shown_name};
use crate::app::App;
use crate::theme;

pub(crate) const ROW_HEIGHT: f32 = 24.0;
const INDENT: f32 = 22.0;

struct Dragged(Vec<AccountId>);

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Name,
    Username,
    DisplayName,
    SignIn,
    Presence,
    LastUsed,
}

impl Column {
    fn title(self) -> &'static str {
        match self {
            Self::Name => "Alias or name",
            Self::Username => "Username",
            Self::DisplayName => "Display name",
            Self::SignIn => "Sign-in",
            Self::Presence => "Presence",
            Self::LastUsed => "Last used",
        }
    }
}

/// Columns with their left edge and width. Narrow windows drop the names first.
fn columns(width: f32, hide: bool, presence: bool) -> Vec<(Column, f32, f32)> {
    let mut fixed = vec![(Column::SignIn, 74.0)];
    if presence {
        fixed.push((Column::Presence, 82.0));
    }
    fixed.push((Column::LastUsed, 88.0));
    let mut used: f32 = fixed.iter().map(|c| c.1).sum();
    let mut names = Vec::new();
    for (column, size) in [(Column::Username, 150.0), (Column::DisplayName, 140.0)] {
        if !hide && width - used - size >= 180.0 {
            names.push((column, size));
            used += size;
        }
    }
    let mut left = 0.0;
    std::iter::once((Column::Name, (width - used).max(120.0)))
        .chain(names)
        .chain(fixed)
        .map(|(column, size)| {
            left += size;
            (column, left - size, size)
        })
        .collect()
}

fn text(
    painter: &egui::Painter,
    left: f32,
    middle: f32,
    width: f32,
    content: &str,
    font: FontId,
    colour: Color32,
) {
    let mut job = LayoutJob::simple_singleline(content.to_owned(), font, colour);
    job.wrap = TextWrapping::truncate_at_width((width - 8.0).max(0.0));
    let galley = painter.layout_job(job);
    let top = middle - galley.size().y / 2.0;
    painter.galley(Pos2::new(left, top), Arc::clone(&galley), colour);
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
}

pub(super) fn show(app: &mut App, ui: &mut egui::Ui) {
    if app.accounts.is_empty() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.heading("No accounts yet");
            ui.label(
                "Add one with Quick Log In, or bring over your accounts from the original app.",
            );
            ui.add_space(8.0);
            if ui.button("Add with Quick Log In").clicked() {
                app.open_add_account();
            }
            if ui.button("Import from the original app\u{2026}").clicked() {
                app.open_import();
            }
        });
        return;
    }
    let rows = app.rows();
    app.rows_shown = rows.len();
    if rows.is_empty() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(format!(
                "No account matches \u{201c}{}\u{201d}.",
                app.search.trim()
            ));
            if ui.button("Clear the search").clicked() {
                app.search.clear();
            }
        });
        return;
    }

    let width = ui.available_width() - ui.spacing().scroll.bar_width - 4.0;
    let columns = columns(
        width,
        app.settings.general.hide_usernames,
        app.settings.general.show_presence,
    );
    let font = TextStyle::Body.resolve(ui.style());
    let weak = ui.visuals().weak_text_color();
    let (header, _) = ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), Sense::hover());
    for &(column, left, size) in &columns {
        text(
            ui.painter(),
            header.left() + left + INDENT,
            header.center().y,
            size,
            column.title(),
            TextStyle::Small.resolve(ui.style()),
            weak,
        );
    }

    ui.spacing_mut().item_spacing.y = 0.0;
    let mut area = egui::ScrollArea::vertical()
        .auto_shrink(false)
        // Dragging moves accounts, so it must not also scroll.
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..egui::scroll_area::ScrollSource::ALL
        });
    let height = ui.available_height();
    if let Some(offset) = app.scroll_to {
        area = area.vertical_scroll_offset(offset);
    } else if std::mem::take(&mut app.scroll_to_cursor)
        && let Some(cursor) = app.selection.cursor
        && let Some(at) = rows
            .iter()
            .position(|r| matches!(r, Row::Account(i) if app.accounts[*i].id == cursor))
    {
        let top = at as f32 * ROW_HEIGHT;
        let offset = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id("accounts"))
            .map_or(0.0, |s| s.clamped_offset().y);
        if top < offset {
            area = area.vertical_scroll_offset(top);
        } else if top + ROW_HEIGHT > offset + height {
            area = area.vertical_scroll_offset(top + ROW_HEIGHT - height);
        }
    }
    let mut toggled = None;
    let mut dropped: Option<(Arc<Dragged>, DropTarget)> = None;
    area.id_salt("accounts")
        .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
            let dragging = egui::DragAndDrop::has_payload_of_type::<Dragged>(ui.ctx());
            if dragging && let Some(pointer) = ui.ctx().pointer_interact_pos() {
                let view = ui.clip_rect();
                if pointer.y < view.top() + ROW_HEIGHT {
                    ui.scroll_with_delta(egui::vec2(0.0, 8.0));
                    ui.ctx().request_repaint();
                } else if pointer.y > view.bottom() - ROW_HEIGHT {
                    ui.scroll_with_delta(egui::vec2(0.0, -8.0));
                    ui.ctx().request_repaint();
                }
            }
            for row in &rows[range] {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), Sense::hover());
                match row {
                    Row::Group {
                        raw,
                        name,
                        count,
                        collapsed,
                    } => {
                        let id = ui.scope_id().with(("group", raw));
                        let response = ui.interact(rect, id, Sense::click());
                        let label = format!(
                            "{name} ({count}){}",
                            if *collapsed { ", collapsed" } else { "" }
                        );
                        response
                            .widget_info(|| egui::WidgetInfo::labeled(Role::Button, true, &label));
                        group_row(ui, rect, &response, name, *count, *collapsed, &font);
                        if response.clicked() {
                            toggled = Some(raw.clone());
                        }
                        if let Some(payload) = response.dnd_release_payload::<Dragged>() {
                            dropped = Some((payload, DropTarget::Group(raw.clone())));
                        }
                    }
                    Row::Account(at) => {
                        account_row(app, ui, rect, &columns, *at, &font, &mut dropped);
                    }
                }
            }
        });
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
    ui: &egui::Ui,
    rect: Rect,
    response: &egui::Response,
    name: &str,
    count: usize,
    collapsed: bool,
    font: &FontId,
) {
    let painter = ui.painter();
    let visuals = ui.visuals();
    let back = if response.hovered() || response.has_focus() {
        visuals.widgets.hovered.bg_fill
    } else {
        visuals.widgets.inactive.bg_fill
    };
    painter.rect_filled(rect.shrink2(egui::vec2(0.0, 1.0)), 2.0, back);
    let centre = Pos2::new(rect.left() + 10.0, rect.center().y);
    let points = if collapsed {
        [(-2.5, -4.0), (3.5, 0.0), (-2.5, 4.0)]
    } else {
        [(-4.0, -2.5), (4.0, -2.5), (0.0, 3.5)]
    };
    painter.add(egui::Shape::convex_polygon(
        points.map(|(x, y)| centre + egui::vec2(x, y)).to_vec(),
        visuals.text_color(),
        Stroke::NONE,
    ));
    let left = rect.left() + INDENT;
    text(
        painter,
        left,
        rect.center().y,
        rect.width() - INDENT,
        &format!("{name}  ({count})"),
        font.clone(),
        visuals.text_color(),
    );
}

fn account_row(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    columns: &[(Column, f32, f32)],
    at: usize,
    font: &FontId,
    dropped: &mut Option<(Arc<Dragged>, DropTarget)>,
) {
    let account = &app.accounts[at];
    let id = account.id;
    let hide = app.settings.general.hide_usernames;
    let now = OffsetDateTime::now_utc();
    let selected = app.selection.contains(id);
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());

    let visuals = ui.visuals().clone();
    let shades = theme::status(visuals.dark_mode);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 2.0, visuals.selection.bg_fill);
    } else if response.hovered() {
        painter.rect_filled(rect, 2.0, visuals.widgets.hovered.weak_bg_fill);
    }
    if app.selection.cursor == Some(id) || response.has_focus() {
        painter.rect_stroke(
            rect,
            2.0,
            visuals.selection.stroke,
            egui::StrokeKind::Inside,
        );
    }

    let name = shown_name(account, hide, at + 1);
    let health = app.health.get(&id).copied().unwrap_or_default();
    let (health_word, health_shade) = match health {
        SessionHealth::Unknown => ("\u{2014}", visuals.weak_text_color()),
        SessionHealth::Healthy => ("OK", shades.good),
        SessionHealth::Stale => ("Stale", shades.caution),
        SessionHealth::Expired => ("Expired", shades.bad),
        SessionHealth::Moderated => ("Restricted", shades.bad),
    };
    let (presence_word, presence_shade) = match app.presence.get(&account.user_id) {
        Some(PresenceKind::Online) => ("Online", shades.busy),
        Some(PresenceKind::InGame) => ("In game", shades.good),
        Some(PresenceKind::InStudio) => ("Studio", shades.caution),
        Some(PresenceKind::Offline) => ("Offline", visuals.weak_text_color()),
        None => ("\u{2014}", visuals.weak_text_color()),
    };
    let idle = aged(account, app.settings.general.aging_days, now);
    let mut spoken = vec![name.clone()];
    let middle = rect.center().y;
    if idle.is_some() {
        painter.circle_filled(Pos2::new(rect.left() + 11.0, middle), 3.5, shades.caution);
    }
    for &(column, left, size) in columns {
        let left = rect.left() + left + INDENT;
        let (content, colour) = match column {
            Column::Name => (name.clone(), visuals.text_color()),
            Column::Username => (account.username.clone(), visuals.weak_text_color()),
            Column::DisplayName => (
                account.display_name.clone().unwrap_or_default(),
                visuals.weak_text_color(),
            ),
            Column::SignIn => (health_word.to_owned(), health_shade),
            Column::Presence => (presence_word.to_owned(), presence_shade),
            Column::LastUsed => {
                let colour = if idle.is_some() {
                    shades.caution
                } else {
                    visuals.weak_text_color()
                };
                (last_used_text(account, now), colour)
            }
        };
        if column != Column::Name && content != "\u{2014}" && !content.is_empty() {
            spoken.push(format!("{}: {content}", column.title()));
        }
        text(painter, left, middle, size, &content, font.clone(), colour);
    }
    let spoken = spoken.join(", ");
    response.widget_info(|| egui::WidgetInfo::selected(Role::Button, true, selected, &spoken));
    let response = match idle {
        Some(days) => response.on_hover_text(format!("Not used for {days} days")),
        None => response,
    };

    if response.clicked() {
        let modifiers = ui.input(|i| i.modifiers);
        let visible = app.visible();
        app.selection
            .click(id, modifiers.command, modifiers.shift, &visible);
    }
    if response.double_clicked() {
        app.focus_alias = true;
    }
    if response.secondary_clicked() && !app.selection.contains(id) {
        app.selection.set(id);
    }
    response.context_menu(|ui| app.account_menu(ui));
    if app.open_menu && app.selection.contains(id) {
        egui::Popup::menu(&response)
            .open(true)
            .show(|ui| app.account_menu(ui));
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
    let after = ui
        .ctx()
        .pointer_interact_pos()
        .is_some_and(|p| p.y > rect.center().y);
    if response.dnd_hover_payload::<Dragged>().is_some() {
        let y = if after { rect.bottom() } else { rect.top() };
        ui.painter().hline(
            rect.x_range(),
            y,
            Stroke::new(2.0, visuals.selection.stroke.color),
        );
    }
    if let Some(payload) = response.dnd_release_payload::<Dragged>() {
        *dropped = Some((payload, DropTarget::Beside { id, after }));
    }
}
