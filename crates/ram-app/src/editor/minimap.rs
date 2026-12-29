//! The whole text in small, beside the scroll bar.

use eframe::egui::{Mesh, Pos2, Rect, Response, Sense, Ui, WidgetInfo, accesskit::Role, vec2};

use super::language::{self, Span};
use crate::theme::Palette;

pub(super) const WIDTH: f32 = 84.0;
const LINE: f32 = 2.0;
const COLUMN: f32 = 1.0;
const PAD: f32 = 6.0;

/// The text and how much of it is on screen, in points.
pub(super) struct View<'a> {
    pub text: &'a str,
    pub lines: &'a [usize],
    pub spans: &'a [Span],
    /// Lines to mark, with their colour.
    pub marks: Vec<(usize, eframe::egui::Color32)>,
    pub offset: f32,
    pub visible: f32,
    pub content: f32,
}

/// Paints it into `rect` and returns the offset to scroll to when it is used.
pub(super) fn show(ui: &mut Ui, rect: Rect, view: &View<'_>, p: &Palette) -> Option<f32> {
    let id = ui.scope_id().with("minimap");
    let response = ui.interact(rect, id, Sense::CLICK | Sense::DRAG);
    response.widget_info(|| WidgetInfo::labeled(Role::ScrollBar, true, "Minimap"));
    let painter = ui.painter_at(rect);
    painter.vline(rect.left() + 0.5, rect.y_range(), (1.0, p.row_line));

    let full = view.lines.len() as f32 * LINE;
    let spare = (view.content - view.visible).max(0.0);
    let part = if spare > 0.0 {
        view.offset / spare
    } else {
        0.0
    };
    // A text longer than the map slides past as the editor scrolls.
    let slid = (full - rect.height()).max(0.0) * part;
    let ratio = full / view.content.max(1.0);
    let top = rect.top() + view.offset * ratio - slid;
    let slider = Rect::from_min_size(
        Pos2::new(rect.left() + 1.0, top),
        vec2(
            rect.width() - 1.0,
            (view.visible * ratio).min(full).max(12.0),
        ),
    );
    if spare > 0.0 {
        let hot = response.hovered() || response.dragged();
        let strength = if hot { 0.16 } else { 0.08 };
        painter.rect_filled(slider, 0, p.text.gamma_multiply(strength));
    }

    let first = (slid / LINE) as usize;
    let last = (first + (rect.height() / LINE) as usize + 2).min(view.lines.len());
    let mut mesh = Mesh::default();
    for line in first..last {
        let start = view.lines[line];
        let end = view.lines.get(line + 1).map_or(view.text.len(), |n| n - 1);
        let y = rect.top() + line as f32 * LINE - slid;
        draw_line(
            &mut mesh,
            view,
            start..end,
            Pos2::new(rect.left() + PAD, y),
            rect,
            p,
        );
    }
    painter.add(mesh);
    for (line, colour) in &view.marks {
        let y = rect.top() + *line as f32 * LINE - slid;
        let mark = Rect::from_min_size(Pos2::new(rect.left() + 1.0, y), vec2(rect.width(), LINE));
        painter.rect_filled(mark, 0, colour.gamma_multiply(0.7));
    }
    scrolled(&response, view, slider, spare, rect.height().min(full))
}

fn draw_line(
    mesh: &mut Mesh,
    view: &View<'_>,
    line: std::ops::Range<usize>,
    at: Pos2,
    rect: Rect,
    p: &Palette,
) {
    let mut next = view.spans.partition_point(|s| s.range.end <= line.start);
    let mut run: Option<(f32, eframe::egui::Color32)> = None;
    let mut x = at.x;
    let mut finish = |run: &mut Option<(f32, eframe::egui::Color32)>, x: f32| {
        if let Some((from, colour)) = run.take() {
            let max = Pos2::new(x.min(rect.right()), at.y + LINE * 0.75);
            let shape = Rect::from_min_max(Pos2::new(from, at.y), max);
            mesh.add_colored_rect(shape, colour.gamma_multiply(0.55));
        }
    };
    for (n, c) in view.text[line.clone()].char_indices() {
        if x >= rect.right() {
            break;
        }
        let byte = line.start + n;
        while view.spans.get(next).is_some_and(|s| s.range.end <= byte) {
            next += 1;
        }
        let span = view.spans.get(next).filter(|s| s.range.start <= byte);
        let colour = span.map_or(p.text2, |s| language::colour(s.kind, p));
        if c.is_whitespace() {
            finish(&mut run, x);
        } else if run.is_none_or(|(_, old)| old != colour) {
            finish(&mut run, x);
            run = Some((x, colour));
        }
        x += if c == '\t' { 4.0 * COLUMN } else { COLUMN };
    }
    finish(&mut run, x);
}

fn scrolled(
    response: &Response,
    view: &View<'_>,
    slider: Rect,
    spare: f32,
    height: f32,
) -> Option<f32> {
    let pointer = response.interact_pointer_pos()?;
    let travel = (height - slider.height()).max(1.0);
    let wanted = if response.dragged() && response.drag_delta().y != 0.0 {
        view.offset + response.drag_delta().y / travel * spare
    } else if response.is_pointer_button_down_on() && !slider.contains(pointer) {
        // The slider jumps to the pointer.
        view.offset + (pointer.y - slider.center().y) / travel * spare
    } else {
        return None;
    };
    Some(wanted.clamp(0.0, spare))
}
