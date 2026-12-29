//! Notices in the bottom right corner. The newest lies on top of the others,
//! and all are shown while the pointer or the keyboard is on them.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, vec2,
};
use ram_core::Severity;

use crate::app::{App, Notice, NoticeAction, Tab};
use crate::icons::{self, Icon};
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Tone};

const WIDTH: f32 = 356.0;
const EDGE: f32 = 16.0;
/// Room for the round button on the corner of a card.
const CORNER: f32 = 8.0;
/// What shows of each card behind the newest.
const PEEK: f32 = 9.0;
const MAX_PEEKS: usize = 2;
/// Of the message, and of what to do next.
const MAX_LINES: usize = 5;
const SHOWN_FOR: Duration = Duration::from_secs(5);
const FADE: Duration = Duration::from_millis(150);
/// Longer gaps between frames mean that nobody saw them.
const LONGEST_STEP: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(crate) struct Toasts {
    /// Height of a bar at the foot of the page whose buttons stay reachable.
    /// Set by the page in each frame.
    pub foot: f32,
    /// Where they were in the last frame.
    area: Option<Rect>,
    focused: bool,
    last_frame: Option<Instant>,
}

/// Only news that asks for nothing goes away by itself.
fn passes(notice: &Notice) -> bool {
    notice.severity == Severity::Info && notice.action.is_none()
}

/// Lets time pass for the notices on screen. `held` while they are being read.
fn age(notices: &mut Vec<Notice>, step: Duration, held: bool) {
    for notice in notices.iter_mut() {
        let aged = notice.age + step;
        notice.age = if held {
            aged.min(FADE).max(notice.age)
        } else {
            aged
        };
    }
    notices.retain(|n| !passes(n) || n.age < SHOWN_FOR);
}

#[derive(Default)]
struct Pressed {
    dismiss: bool,
    act: bool,
    focused: bool,
}

pub(super) fn show(app: &mut App, ctx: &egui::Context) {
    let now = Instant::now();
    let last = app.toasts.last_frame.replace(now).unwrap_or(now);
    let step = now.saturating_duration_since(last).min(LONGEST_STEP);
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    let over = app.dialog.is_none()
        && (app.toasts.area.zip(pointer)).is_some_and(|(area, at)| area.contains(at));
    let open = over || app.toasts.focused;
    // Left alone while another window is in use, so that nothing is missed.
    let away = !ctx.input(|i| i.raw.focused);
    age(&mut app.notices, step, open || away);
    if app.notices.is_empty() && app.unsaved.is_none() {
        app.toasts = Toasts::default();
        return;
    }
    if app.animate && app.notices.iter().any(|n| n.age < FADE) {
        ctx.request_repaint();
    } else if !open && !away && app.notices.iter().any(passes) {
        ctx.request_repaint_after(LONGEST_STEP);
    }

    // A shutdown that can still be stopped is never behind another card.
    let urgent = |n: &Notice| n.action == Some(NoticeAction::CancelPower);
    let stack: Vec<usize> = (0..app.notices.len())
        .filter(|&at| !urgent(&app.notices[at]))
        .collect();
    let always: Vec<usize> = (0..app.notices.len())
        .filter(|&at| urgent(&app.notices[at]))
        .collect();
    let screen = ctx.content_rect();
    let below = std::mem::take(&mut app.toasts.foot) + EDGE;
    let width = WIDTH.min(screen.width() - 2.0 * EDGE);
    let tallest = (screen.height() - theme::TITLE_BAR - below - EDGE).max(80.0);
    let (mut again, mut chosen, mut focused) = (false, None, false);
    let shown = egui::Area::new(egui::Id::unique("toasts"))
        // Above the page and below menus and dialogs.
        .order(egui::Order::Middle)
        .anchor(Align2::RIGHT_BOTTOM, vec2(-EDGE, -below))
        .show(ctx, |ui| {
            ui.set_width(width + CORNER);
            let scroll = egui::ScrollArea::vertical()
                .max_height(tallest)
                .min_scrolled_height(tallest)
                .stick_to_bottom(true);
            scroll.show(ui, |ui| {
                ui.set_width(width + CORNER);
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut card = |ui: &mut Ui, at: usize| {
                    let notice = &app.notices[at];
                    let pressed = notice_card(ui, notice, app.animate);
                    focused |= pressed.focused;
                    if pressed.dismiss || pressed.act {
                        chosen = Some((at, notice.action.filter(|_| pressed.act)));
                    }
                };
                if open {
                    for &at in &stack {
                        card(ui, at);
                    }
                } else if let Some((&newest, behind)) = stack.split_last() {
                    peeks(ui, behind.len());
                    card(ui, newest);
                }
                for &at in &always {
                    card(ui, at);
                }
                if let Some(why) = &app.unsaved {
                    let next = format!("{} {}", why.message, why.next_step);
                    let save = Some(Button::new("Save again").primary());
                    let text = ("Changes not saved", next.as_str());
                    let pressed = toast(ui, Tone::Error, text, save, false);
                    again = pressed.act;
                    focused |= pressed.focused;
                }
            });
        });
    let area = shown.response.rect;
    if app.toasts.area.is_none_or(|old| old.size() != area.size()) {
        // Placed by its last size.
        ctx.request_discard("size of the notices");
    }
    app.toasts.area = Some(area);
    app.toasts.focused = focused;

    if again {
        app.save_again();
    }
    if let Some((at, action)) = chosen {
        app.notices.remove(at);
        app.toasts.focused = false;
        match action {
            Some(NoticeAction::MultiInstance) => app.open_settings(Tab::MultiInstance),
            Some(NoticeAction::SignIn(id)) => app.open_cookie(Some(id)),
            Some(NoticeAction::OpenBrowser(id)) => app.open_browser(id, crate::browser::HOME),
            Some(NoticeAction::Update) => app.open_settings(Tab::About),
            Some(NoticeAction::CancelPower) => app.cancel_power(),
            None => {}
        }
    }
}

/// The edges of the cards behind the newest one.
fn peeks(ui: &mut Ui, behind: usize) {
    let shown = behind.min(MAX_PEEKS);
    if shown == 0 {
        return;
    }
    let p = widgets::palette(ui);
    let size = vec2(ui.available_width(), shown as f32 * PEEK);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let words = format!("{behind} more");
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &words));
    for depth in (1..=shown).rev() {
        let inset = depth as f32 * PEEK;
        // The card of the newest covers the lower part.
        let top = rect.bottom() + CORNER - inset;
        let card = Rect::from_min_max(
            Pos2::new(rect.left() + CORNER + inset, top),
            Pos2::new(rect.right() - inset, top + 2.0 * PEEK),
        );
        let line = Stroke::new(1.0, p.border);
        let radius = theme::RADIUS_CARD;
        ui.painter()
            .rect(card, radius, p.surface, line, StrokeKind::Inside);
    }
}

fn notice_card(ui: &mut Ui, notice: &Notice, animate: bool) -> Pressed {
    let tone = match notice.severity {
        Severity::Info => Tone::Success,
        Severity::Warning => Tone::Warning,
        Severity::Error => Tone::Error,
    };
    let words = notice.action.map(|action| match action {
        NoticeAction::MultiInstance => "Open settings",
        NoticeAction::SignIn(_) => "Sign in again",
        NoticeAction::OpenBrowser(_) => "Open browser",
        NoticeAction::Update => "See update",
        NoticeAction::CancelPower => "Cancel it",
    });
    let text = (notice.text.message.as_str(), notice.text.next_step.as_str());
    ui.scope(|ui| {
        if animate && notice.age < FADE {
            let shown = notice.age.as_secs_f32() / FADE.as_secs_f32();
            ui.multiply_opacity(shown.max(0.2));
        }
        toast(ui, tone, text, words.map(Button::new), true)
    })
    .inner
}

/// One card with an icon, its text and at most one button.
fn toast(
    ui: &mut Ui,
    tone: Tone,
    (title, body): (&str, &str),
    button: Option<Button<'_>>,
    dismiss: bool,
) -> Pressed {
    let p = widgets::palette(ui);
    let mut pressed = Pressed::default();
    let outside = egui::Margin {
        left: CORNER as i8,
        right: 0,
        top: CORNER as i8,
        bottom: 0,
    };
    let frame = egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .outer_margin(outside);
    let card = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let mark = match tone {
                Tone::Error => Icon::Error,
                Tone::Warning => Icon::Warn,
                Tone::Success => Icon::OkCircle,
                Tone::Plain | Tone::Muted => Icon::Info,
            };
            widgets::icon(ui, mark, tone.colour(p));
            ui.vertical(|ui| {
                line(ui, title, Type::Strong, p.text);
                line(ui, body, Type::Body, p.text3);
                if let Some(button) = button {
                    ui.add_space(8.0);
                    let response = ui.add(button);
                    pressed.act = response.clicked();
                    pressed.focused = response.has_focus();
                }
            });
        });
    });
    if dismiss {
        let at = card.response.rect.min + vec2(CORNER + 4.0, CORNER + 4.0);
        let area = Rect::from_center_size(at, vec2(20.0, 20.0));
        let response = ui.interact(area, ui.next_auto_id(), Sense::click());
        ui.skip_ahead_auto_ids(1);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Dismiss"));
        let fill = if response.hovered() {
            p.selected
        } else {
            p.surface
        };
        let edge = if response.has_focus() {
            p.accent
        } else {
            p.border
        };
        ui.painter().circle(at, 10.0, fill, Stroke::new(1.0, edge));
        icons::paint(ui.painter(), Icon::Close, at, 11.0, p.text2);
        pressed.dismiss = response.clicked();
        pressed.focused |= response.has_focus();
    }
    pressed
}

/// Wrapped text. What does not fit is cut off and shown on hover.
fn line(ui: &mut Ui, words: &str, style: Type, colour: egui::Color32) {
    if words.trim().is_empty() {
        return;
    }
    let format = egui::TextFormat {
        line_height: Some(style.line_height()),
        ..egui::TextFormat::simple(style.font(), colour)
    };
    let mut job = egui::text::LayoutJob::single_section(words.to_owned(), format);
    job.wrap.max_rows = MAX_LINES;
    ui.add(egui::Label::new(job).wrap());
}

#[cfg(test)]
mod tests {
    use ram_core::Explanation;

    use super::*;

    fn notice(severity: Severity, action: Option<NoticeAction>) -> Notice {
        Notice {
            severity,
            text: Explanation {
                message: "Fake".into(),
                next_step: String::new(),
            },
            action,
            age: Duration::ZERO,
        }
    }

    #[test]
    fn only_plain_news_goes_away_and_not_while_it_is_read() {
        let mut all = vec![
            notice(Severity::Info, None),
            notice(Severity::Info, Some(NoticeAction::Update)),
            notice(Severity::Warning, None),
            notice(Severity::Error, None),
        ];
        age(&mut all, SHOWN_FOR * 2, true);
        assert_eq!(all.len(), 4);
        age(&mut all, SHOWN_FOR / 2, false);
        assert_eq!(all.len(), 4);
        age(&mut all, SHOWN_FOR / 2, false);
        assert_eq!(all.len(), 3);
        age(&mut all, SHOWN_FOR * 100, false);
        assert_eq!(all.len(), 3);
        assert!(all.iter().all(|n| !passes(n)));
    }
}
