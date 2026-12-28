//! What surrounds every page: sidebar, title bar, window buttons and notices.

use eframe::egui::{
    self, Align2, Color32, Pos2, Rect, Sense, Ui, ViewportCommand, WidgetInfo, accesskit::Role,
    vec2,
};
use ram_core::{Explanation, Severity};

use crate::app::{App, NoticeAction, Tab};
use crate::icons::{self, Icon};
use crate::theme::{self, Type};
use crate::view::Page;
use crate::widgets::{self, Button, Tone};
use crate::win;

const WINDOW_BUTTON: egui::Vec2 = vec2(40.0, theme::TITLE_BAR);
const MAX_SHOWN_NOTICES: usize = 3;

pub(super) fn sidebar(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    let small = app.narrow;
    let width = if small {
        theme::SIDEBAR_COLLAPSED
    } else {
        theme::SIDEBAR
    };
    let frame = egui::Frame::new()
        .fill(p.surface)
        .inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 0,
            bottom: 8,
        });
    let mut chosen = None;
    egui::Panel::left("sidebar")
        .exact_size(width)
        .resizable(false)
        .frame(frame)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let size = vec2(ui.available_width(), theme::TITLE_BAR);
            let (top, _) = ui.allocate_exact_size(size, Sense::hover());
            let x = if small {
                top.center().x
            } else {
                top.left() + 18.0
            };
            let at = Pos2::new(x, top.center().y);
            icons::paint(ui.painter(), Icon::Mark, at, 18.0, p.text);
            if !small {
                let at = Pos2::new(top.left() + 34.0, top.center().y);
                ui.painter()
                    .text(at, Align2::LEFT_CENTER, "Suigin", Type::Page.font(), p.text);
            }
            if search_box(ui, small) {
                app.open_palette();
            }
            ui.add_space(6.0);
            for page in Page::ALL.into_iter().filter(|page| !page.def().foot) {
                if entry(app, ui, page, small) {
                    chosen = Some(page);
                }
            }
            let feet: Vec<Page> = Page::ALL.into_iter().filter(|p| p.def().foot).collect();
            let height = feet.len() as f32 * (theme::CONTROL + 2.0);
            ui.add_space((ui.available_height() - height).max(0.0));
            for page in feet {
                if entry(app, ui, page, small) {
                    chosen = Some(page);
                }
            }
            let edge = ui.clip_rect();
            ui.painter()
                .vline(edge.right() - 0.5, edge.y_range(), (1.0, p.border));
        });
    if let Some(page) = chosen {
        app.open_page(page);
    }
}

/// Opens the command palette.
fn search_box(ui: &mut Ui, small: bool) -> bool {
    let p = widgets::palette(ui);
    let size = vec2(ui.available_width(), theme::CONTROL);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Search everything"));
    let fill = if response.hovered() {
        p.selected
    } else {
        p.background
    };
    ui.painter().rect(
        rect,
        theme::RADIUS_CONTROL,
        fill,
        egui::Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
    let x = if small {
        rect.center().x
    } else {
        rect.left() + 16.0
    };
    let at = Pos2::new(x, rect.center().y);
    icons::paint(ui.painter(), Icon::Search, at, theme::ICON, p.text3);
    if !small {
        for (words, style, x, align) in [
            (
                "Search",
                Type::Body,
                rect.left() + 32.0,
                Align2::LEFT_CENTER,
            ),
            (
                "Ctrl K",
                Type::Secondary,
                rect.right() - 8.0,
                Align2::RIGHT_CENTER,
            ),
        ] {
            let at = Pos2::new(x, rect.center().y);
            ui.painter().text(at, align, words, style.font(), p.text3);
        }
    }
    response
        .on_hover_text("Search everything, Ctrl K")
        .clicked()
}

fn entry(app: &App, ui: &mut Ui, page: Page, small: bool) -> bool {
    let p = widgets::palette(ui);
    let def = page.def();
    let on = app.page == page;
    let size = vec2(ui.available_width(), theme::CONTROL);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, def.title));
    if on {
        ui.painter()
            .rect_filled(rect, theme::RADIUS_CONTROL, p.selected);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, theme::RADIUS_CONTROL, p.hover);
    }
    widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
    let colour = if on { p.text } else { p.text2 };
    let x = if small {
        rect.center().x
    } else {
        rect.left() + 16.0
    };
    let at = Pos2::new(x, rect.center().y);
    icons::paint(ui.painter(), def.icon, at, theme::ICON, colour);
    if !small {
        let style = if on { Type::Strong } else { Type::Body };
        ui.painter().text(
            Pos2::new(rect.left() + 32.0, rect.center().y),
            Align2::LEFT_CENTER,
            def.title,
            style.font(),
            colour,
        );
        if let Some(count) = (def.count)(app) {
            ui.painter().text(
                Pos2::new(rect.right() - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                count.to_string(),
                Type::Secondary.font(),
                p.text3,
            );
        }
    }
    let response = if small {
        response.on_hover_text(def.title)
    } else {
        response
    };
    response.clicked()
}

/// The 40 px bar. Returns the areas in it that are controls.
pub(super) fn title_bar(app: &mut App, ui: &mut Ui, page: Option<Page>) -> Vec<Rect> {
    let p = widgets::palette(ui);
    let mut controls = Vec::new();
    egui::Panel::top("title bar")
        .exact_size(theme::TITLE_BAR)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| {
            let bar = ui.max_rect();
            ui.spacing_mut().item_spacing.x = 8.0;
            let title = match page {
                Some(page) => page.def().title,
                None => "Suigin",
            };
            let text = ui
                .painter()
                .layout_no_wrap(title.to_owned(), Type::Page.font(), p.text);
            let at = Pos2::new(bar.left() + 16.0, bar.center().y - text.size().y / 2.0);
            ui.painter().galley(at, text, p.text);

            let buttons = 3.0 * WINDOW_BUTTON.x;
            if let Some(page) = page {
                // Right-aligned with last frame's width, so that Tab still
                // goes from left to right.
                let id = egui::Id::unique(("title actions", page.def().title, app.narrow));
                let known: Option<f32> = ui.data(|d| d.get_temp(id));
                let width = known.unwrap_or(0.0);
                let right = bar.right() - buttons - 4.0;
                let area =
                    Rect::from_min_max(Pos2::new(right - width, bar.top()), bar.right_bottom());
                let used = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(area.with_max_x(area.left() + 2000.0))
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        |ui| (page.def().actions)(app, ui),
                    )
                    .response
                    .rect;
                let used_width = if used.width() > 1999.0 {
                    0.0
                } else {
                    used.width()
                };
                if known != Some(used_width) {
                    ui.data_mut(|d| d.insert_temp(id, used_width));
                    ui.ctx().request_discard("title bar width");
                }
                controls.push(used.with_max_x(used.left() + used_width));
            }
            let area = Rect::from_min_max(
                Pos2::new(bar.right() - buttons, bar.top()),
                bar.right_bottom(),
            );
            // Above a dialog's backdrop: a window can always be closed.
            egui::Area::new(egui::Id::unique("window buttons"))
                .order(egui::Order::Tooltip)
                .fixed_pos(area.min)
                // Moved on screen by egui, its layer would cover the bar.
                .constrain(false)
                .show(ui.ctx(), |ui| window_buttons(app, ui, area));
            controls.push(area);
            ui.painter()
                .hline(bar.x_range(), bar.bottom() - 0.5, (1.0, p.border));
        });
    controls
}

fn window_buttons(app: &App, ui: &mut Ui, area: Rect) {
    ui.allocate_rect(area, Sense::hover());
    let maximised = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    let p = widgets::palette(ui);
    let button = |ui: &mut Ui, at: usize, name: &str, forced: bool| {
        let min = area.min + vec2(at as f32 * WINDOW_BUTTON.x, 0.0);
        let rect = Rect::from_min_size(min, WINDOW_BUTTON);
        let response = ui.interact(rect, ui.scope_id().with(name), Sense::CLICK);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let hot = response.hovered() || forced;
        let mut colour = p.text2;
        if hot {
            let close = at == 2;
            let fill = if close {
                Color32::from_rgb(0xc4, 0x2b, 0x1c)
            } else {
                p.selected
            };
            ui.painter().rect_filled(rect, 0, fill);
            colour = if close { Color32::WHITE } else { p.text };
        }
        (rect, colour, response.clicked())
    };

    let (rect, colour, clicked) = button(ui, 0, "Minimise", false);
    icons::paint(ui.painter(), Icon::Min, rect.center(), theme::ICON, colour);
    if clicked {
        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
    }

    let over = app.frame.as_ref().is_some_and(win::Frame::over_maximise);
    let name = if maximised { "Restore" } else { "Maximise" };
    let (rect, colour, clicked) = button(ui, 1, name, over);
    let square = Rect::from_center_size(rect.center(), vec2(9.0, 9.0));
    let line = egui::Stroke::new(1.0, colour);
    if maximised {
        let back = square.shrink(1.0).translate(vec2(2.0, -2.0));
        ui.painter()
            .rect_stroke(back, 1, line, egui::StrokeKind::Inside);
        let front = square.shrink(1.0).translate(vec2(-1.0, 1.0));
        ui.painter().rect_filled(front, 1, p.background);
        ui.painter()
            .rect_stroke(front, 1, line, egui::StrokeKind::Inside);
    } else {
        ui.painter()
            .rect_stroke(square, 1, line, egui::StrokeKind::Inside);
    }
    if clicked {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximised));
    }

    let (rect, colour, clicked) = button(ui, 2, "Close window", false);
    icons::paint(
        ui.painter(),
        Icon::Close,
        rect.center(),
        theme::ICON,
        colour,
    );
    if clicked {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
}

/// Tells the window procedure where the title bar and its controls are.
pub(super) fn report_regions(app: &App, ctx: &egui::Context, controls: Vec<Rect>) {
    let Some(frame) = &app.frame else {
        return;
    };
    let scale = ctx.pixels_per_point();
    let physical = |r: Rect| {
        Rect::from_min_max(
            (r.min.to_vec2() * scale).to_pos2(),
            (r.max.to_vec2() * scale).to_pos2(),
        )
    };
    let area = ctx.content_rect();
    // The window buttons are the last three button widths of the bar.
    let maximise = Rect::from_min_size(
        Pos2::new(area.right() - 2.0 * WINDOW_BUTTON.x, area.top()),
        WINDOW_BUTTON,
    );
    // A dialog or a menu may reach into the bar; neither may drag the window.
    let title = if app.row_menu || egui::Popup::is_any_open(ctx) {
        0.0
    } else {
        theme::TITLE_BAR * scale
    };
    frame.set_regions(win::Regions {
        title,
        controls: controls.into_iter().map(physical).collect(),
        maximise: Some(physical(maximise)),
        border: 6.0 * scale,
    });
}

pub(super) fn notices(app: &mut App, ui: &mut Ui) {
    if app.unsaved.is_none() && app.notices.is_empty() {
        return;
    }
    let frame = egui::Frame::new()
        .fill(widgets::palette(ui).background)
        .inner_margin(egui::Margin {
            left: 16,
            right: 16,
            top: 8,
            bottom: 8,
        });
    egui::Panel::top("notices")
        .frame(frame)
        .resizable(false)
        .show(ui, |ui| {
            let mut again = false;
            if let Some(why) = &app.unsaved {
                let body = format!("{} {}", why.message, why.next_step);
                widgets::notice(ui, Tone::Error, "Changes not saved", &body, false, |ui| {
                    again = ui.add(Button::new("Save again").primary()).clicked();
                });
            }
            if again {
                app.save_again();
            }
            let room = MAX_SHOWN_NOTICES - usize::from(app.unsaved.is_some());
            let mut dismissed = None;
            let mut acted = None;
            for (at, notice) in app.notices.iter().enumerate().rev().take(room) {
                let tone = match notice.severity {
                    Severity::Info => Tone::Success,
                    Severity::Warning => Tone::Warning,
                    Severity::Error => Tone::Error,
                };
                let Explanation {
                    message, next_step, ..
                } = &notice.text;
                let close = widgets::notice(ui, tone, message, next_step, true, |ui| {
                    let words = match notice.action {
                        Some(NoticeAction::MultiInstance) => "Open settings",
                        Some(NoticeAction::SignIn(_)) => "Sign in again",
                        Some(NoticeAction::OpenBrowser(_)) => "Open browser",
                        Some(NoticeAction::Update) => "See update",
                        Some(NoticeAction::CancelPower) => "Cancel it",
                        None => return,
                    };
                    if ui.add(Button::new(words)).clicked() {
                        acted = notice.action.map(|action| (at, action));
                    }
                });
                if close {
                    dismissed = Some(at);
                }
            }
            if app.notices.len() > room {
                let more = app.notices.len() - room;
                widgets::hint(ui, &format!("{more} more"));
            }
            if let Some((at, action)) = acted {
                dismissed = Some(at);
                match action {
                    NoticeAction::MultiInstance => app.open_settings(Tab::MultiInstance),
                    NoticeAction::SignIn(id) => app.open_cookie(Some(id)),
                    NoticeAction::OpenBrowser(id) => {
                        app.open_browser(id, crate::browser::HOME);
                    }
                    NoticeAction::Update => app.open_settings(Tab::About),
                    NoticeAction::CancelPower => app.cancel_power(),
                }
            }
            if let Some(at) = dismissed {
                app.notices.remove(at);
            }
        });
}
