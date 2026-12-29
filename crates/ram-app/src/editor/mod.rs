//! A code editor: colours, line numbers, a minimap, find and replace, and marks
//! for problems the app finds in the text.
//!
//! The app keeps the text and an [`Editor`] beside it:
//!
//! ```ignore
//! if self.editor.show(ui, "config.toml", &mut self.text).changed() {
//!     self.editor.problems = check(&self.text);
//! }
//! ```
//!
//! It lays the whole text out, which suits files up to a few thousand lines.

mod bar;
mod change;
pub mod language;
mod minimap;
#[cfg(test)]
mod tests;

use std::ops::Range;
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Event, FontId, Galley, Id, Key, Modifiers, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, TextBuffer, Ui, UiBuilder, Vec2, WidgetInfo,
    accesskit::Role,
    pos2,
    text::{CCursor, CCursorRange, CharIndex, LayoutJob, TextFormat},
    text_edit::TextEditState,
    vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{self, Palette, Type};
use crate::widgets::{self, Tone};

use bar::Bar;
pub use change::Selection;
pub use language::Language;
use language::Span;

/// Height of a line of text.
pub const LINE: f32 = 20.0;
const STATUS: f32 = 24.0;
const PAD: f32 = 6.0;
/// Narrower than this, there is no room for the minimap.
const ROOM_FOR_MAP: f32 = 520.0;

fn font() -> FontId {
    FontId::monospace(13.0)
}

/// Something wrong in the text, underlined, with its message on hover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Bytes of the text.
    pub range: Range<usize>,
    pub tone: Tone,
    pub message: String,
}

/// What is worked out from the text, kept until it changes.
#[derive(Default)]
struct Cache {
    text: String,
    language: &'static str,
    palette: Option<Palette>,
    spans: Vec<Span>,
    /// Where each line starts.
    lines: Vec<usize>,
    job: LayoutJob,
}

impl Cache {
    fn refresh(&mut self, text: &str, language: &'static Language, p: &Palette) {
        let same = self.language == language.name && self.palette == Some(*p);
        if same && self.text == text {
            return;
        }
        text.clone_into(&mut self.text);
        self.language = language.name;
        self.palette = Some(*p);
        self.spans = language::scan(text, language);
        let breaks = text.match_indices('\n').map(|(n, _)| n + 1);
        self.lines = std::iter::once(0).chain(breaks).collect();
        let format = |colour| TextFormat {
            line_height: Some(LINE),
            valign: egui::Align::Center,
            ..TextFormat::simple(font(), colour)
        };
        let mut job = LayoutJob {
            keep_trailing_whitespace: true,
            ..LayoutJob::default()
        };
        let mut at = 0;
        for span in &self.spans {
            if at < span.range.start {
                job.append(&text[at..span.range.start], 0.0, format(p.text));
            }
            let colour = language::colour(span.kind, p);
            job.append(&text[span.range.clone()], 0.0, format(colour));
            at = span.range.end;
        }
        // An empty text needs a section too, for the height of its line.
        if at < text.len() || text.is_empty() {
            job.append(&text[at..], 0.0, format(p.text));
        }
        self.job = job;
    }

    fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|start| *start <= at).max(1) - 1
    }

    /// Without its line break.
    fn line(&self, line: usize) -> Range<usize> {
        let end = self.lines.get(line + 1).map_or(self.text.len(), |n| n - 1);
        self.lines[line]..end
    }

    /// Where `range` is drawn, a rectangle for each line.
    fn rects(&self, galley: &Galley, origin: Pos2, range: &Range<usize>) -> Vec<Rect> {
        let floor = |at: usize| self.text.floor_char_boundary(at);
        let (start, end) = (floor(range.start), floor(range.end));
        let x = |line: usize, at: usize| {
            let column = self.text[self.lines[line]..at].chars().count();
            let row = galley.rows.get(line);
            row.map_or(0.0, |row| row.x_offset(CharIndex(column)))
        };
        let on = |line: usize| {
            let whole = self.line(line);
            let (from, to) = (start.max(whole.start), end.min(whole.end).max(whole.start));
            let top = origin.y + line as f32 * LINE;
            Rect::from_min_max(
                pos2(origin.x + x(line, from), top),
                pos2(origin.x + x(line, to), top + LINE),
            )
        };
        (self.line_of(start)..=self.line_of(end)).map(on).collect()
    }
}

/// One for each text.
pub struct Editor {
    pub language: &'static Language,
    /// What Tab types: spaces or a tab.
    pub unit: &'static str,
    pub read_only: bool,
    pub minimap: bool,
    /// Set by the app, best after each change.
    pub problems: Vec<Problem>,
    selection: Selection,
    cache: Cache,
    bar: Option<Bar>,
    /// Vertical scroll position, in the last frame and wanted for the next.
    offset: f32,
    scroll_to: Option<f32>,
    /// Bring the cursor into view.
    follow: bool,
    moved: bool,
    focus: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new(&language::PLAIN)
    }
}

/// What became of an event before the text field sees it.
#[derive(PartialEq, Eq)]
enum Step {
    Took,
    Passed,
    /// It and all after it are left to the text field, to keep their order.
    Stop,
}

fn char_at(text: &str, byte: usize) -> CCursor {
    CCursor::new(text[..text.floor_char_boundary(byte)].chars().count())
}

fn byte_at(text: &str, cursor: CCursor) -> usize {
    let found = text.char_indices().nth(cursor.index.0);
    found.map_or(text.len(), |(byte, _)| byte)
}

impl Editor {
    pub fn new(language: &'static Language) -> Self {
        Self {
            language,
            unit: "    ",
            read_only: false,
            minimap: true,
            problems: Vec::new(),
            selection: Selection::default(),
            cache: Cache::default(),
            bar: None,
            offset: 0.0,
            scroll_to: None,
            follow: false,
            moved: false,
            focus: false,
        }
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// Selects, scrolls there and takes the keyboard.
    pub fn select(&mut self, selection: Selection) {
        self.selection = selection;
        self.moved = true;
        self.follow = true;
        self.focus = true;
    }

    pub fn open_find(&mut self, text: &str) {
        self.bar = Some(Bar::find(&text[self.clamped(text).range()], false));
    }

    /// Drops the undo history of the text shown under `name`, for one that
    /// must not stay in memory.
    pub fn forget(ui: &Ui, name: &str) {
        let id = Self::id(ui, name);
        ui.data_mut(|data| data.remove::<TextEditState>(id));
    }

    fn id(ui: &Ui, name: &str) -> Id {
        ui.make_persistent_id(("editor", name))
    }

    fn clamped(&self, text: &str) -> Selection {
        let fit = |at: usize| text.floor_char_boundary(at);
        Selection {
            anchor: fit(self.selection.anchor),
            head: fit(self.selection.head),
        }
    }

    /// Fills the space that is left. `name` tells texts apart and is what a
    /// screen reader says. The response is marked changed when `text` was.
    pub fn show(&mut self, ui: &mut Ui, name: &str, text: &mut String) -> Response {
        let p = widgets::palette(ui);
        let id = Self::id(ui, name);
        let whole = ui.available_rect_before_wrap();
        ui.advance_cursor_after_rect(whole);
        self.selection = self.clamped(text);

        // Not while a dialog lies over it.
        let layer = ui.layer_id();
        let mut changed = false;
        if ui.is_enabled() && ui.memory(|m| m.allows_interaction(layer)) {
            self.open_bar(ui, text);
            if ui.memory(|m| m.has_focus(id)) {
                changed = self.take_events(ui, id, text);
            }
        }
        let top = self.bar.as_ref().map_or(0.0, Bar::height);
        let (bar, rest) = whole.split_top_bottom_at_y(whole.top() + top);
        let (body, status) = rest.split_top_bottom_at_y(rest.bottom() - STATUS);
        if self.bar.is_some() {
            changed |= self.show_bar(ui, id, bar, text);
        }
        if self.moved {
            self.moved = false;
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(self.chars(text)));
            state.store(ui.ctx(), id);
        }
        if std::mem::take(&mut self.focus) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        self.cache.refresh(text, self.language, &p);
        let mut response = self.show_body(ui, id, name, body, text, &p);
        self.show_status(ui, status, &p);
        if changed {
            response.mark_changed();
        }
        response
    }

    fn chars(&self, text: &str) -> CCursorRange {
        let [primary, secondary] =
            [self.selection.head, self.selection.anchor].map(|at| char_at(text, at));
        CCursorRange {
            primary,
            secondary,
            h_pos: None,
        }
    }

    // ------------------------------------------------------------- keyboard

    fn open_bar(&mut self, ui: &Ui, text: &str) {
        let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::CTRL, key));
        let selected = &text[self.selection.range()];
        if pressed(Key::F) {
            self.bar = Some(Bar::find(selected, false));
        } else if pressed(Key::H) {
            self.bar = Some(Bar::find(selected, !self.read_only));
        } else if pressed(Key::G) {
            self.bar = Some(Bar::line());
        }
    }

    /// Handles what the text field does not do, or does differently.
    fn take_events(&mut self, ui: &Ui, id: Id, text: &mut String) -> bool {
        let before = text.clone();
        let events = ui.input_mut(|i| std::mem::take(&mut i.events));
        let mut left = Vec::with_capacity(events.len());
        let mut stopped = false;
        for event in events {
            if stopped {
                left.push(event);
                continue;
            }
            let step = self.take_event(ui, id, &event, text);
            stopped = step == Step::Stop;
            if step != Step::Took {
                left.push(event);
            }
        }
        ui.input_mut(|i| i.events = left);
        *text != before
    }

    fn take_event(&mut self, ui: &Ui, id: Id, event: &Event, text: &mut String) -> Step {
        let (language, unit) = (self.language, self.unit);
        match event {
            Event::Copy | Event::Cut if self.selection.is_empty() && !text.is_empty() => {
                if *event == Event::Copy || self.read_only {
                    let line = self.current_line(text);
                    ui.copy_text(format!("{}\n", &text[line]));
                } else {
                    let mut cut = String::new();
                    self.edit(ui, id, text, true, |t, s| cut = change::cut_lines(t, s));
                    ui.copy_text(cut);
                }
                Step::Took
            }
            Event::Copy | Event::Cut | Event::Paste(_) | Event::Ime(_) => Step::Stop,
            _ if self.read_only => Step::Passed,
            Event::Text(new) if !new.is_empty() && new != "\n" && new != "\r" => {
                self.edit(ui, id, text, false, |t, s| {
                    change::type_text(t, s, new, language);
                });
                Step::Took
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => self.take_key(ui, id, *key, *modifiers, unit, text),
            _ => Step::Passed,
        }
    }

    fn take_key(
        &mut self,
        ui: &Ui,
        id: Id,
        key: Key,
        with: Modifiers,
        unit: &str,
        text: &mut String,
    ) -> Step {
        let language = self.language;
        let plain = !with.any() || with.shift_only();
        let alt = with.alt && !with.ctrl;
        match key {
            Key::Enter if with.ctrl && !with.alt => {
                self.edit(ui, id, text, true, |t, s| {
                    *s = Selection::at(change::line_end(t, s.range().end));
                    change::new_line(t, s, unit, language);
                });
            }
            Key::Enter if plain => {
                self.edit(ui, id, text, false, |t, s| {
                    change::new_line(t, s, unit, language);
                });
            }
            Key::Tab if with.shift_only() => {
                self.edit(ui, id, text, true, |t, s| change::outdent(t, s, unit));
            }
            Key::Tab if !with.any() => {
                let many = text[self.selection.range()].contains('\n');
                self.edit(ui, id, text, many, |t, s| {
                    if many {
                        change::indent(t, s, unit);
                    } else {
                        change::insert(t, s, unit);
                    }
                });
            }
            Key::Backspace if plain => {
                let mut took = false;
                self.edit(ui, id, text, false, |t, s| {
                    took = change::backspace(t, s, unit, language);
                });
                if !took {
                    return Step::Stop;
                }
            }
            Key::Slash if with.ctrl && !with.alt => {
                if let Some(mark) = language.line_comment {
                    self.edit(ui, id, text, true, |t, s| {
                        change::toggle_comment(t, s, mark);
                    });
                }
            }
            Key::ArrowUp | Key::ArrowDown if alt => {
                let down = key == Key::ArrowDown;
                self.edit(ui, id, text, true, |t, s| {
                    if with.shift {
                        change::copy_lines(t, s, down);
                    } else {
                        change::move_lines(t, s, down);
                    }
                });
            }
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => return Step::Stop,
            Key::Home | Key::End | Key::PageUp | Key::PageDown => return Step::Stop,
            Key::Backspace | Key::Delete => return Step::Stop,
            // Not AltGr, which types.
            _ if with.command && !with.alt => return Step::Stop,
            _ => return Step::Passed,
        }
        Step::Took
    }

    fn current_line(&self, text: &str) -> Range<usize> {
        let at = self.selection.head;
        change::line_start(text, at)..change::line_end(text, at)
    }

    /// Changes the text beside the text field. `step` makes it one that Ctrl+Z
    /// takes back on its own; typing is grouped by the field.
    fn edit(
        &mut self,
        ui: &Ui,
        id: Id,
        text: &mut String,
        step: bool,
        change: impl FnOnce(&mut String, &mut Selection),
    ) {
        if step {
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            let mut undo = state.undoer();
            undo.add_undo(&(self.chars(text), text.clone()));
            state.set_undoer(undo);
            state.store(ui.ctx(), id);
        }
        change(text, &mut self.selection);
        self.moved = true;
        self.follow = true;
    }

    // -------------------------------------------------------------- drawing

    fn show_body(
        &mut self,
        ui: &mut Ui,
        id: Id,
        name: &str,
        body: Rect,
        text: &mut String,
        p: &Palette,
    ) -> Response {
        ui.painter().rect_filled(body, 0, p.background);
        let digits = self.cache.lines.len().to_string().len().max(3);
        let digit = ui.fonts_mut(|f| f.glyph_width(&font(), '0'));
        let gutter = (digits as f32 * digit + 34.0).ceil();
        let map = if self.minimap && body.width() > ROOM_FOR_MAP {
            minimap::WIDTH
        } else {
            0.0
        };
        let (gutter, rest) = body.split_left_right_at_x(body.left() + gutter);
        let (area, map) = rest.split_left_right_at_x(rest.right() - map);

        let builder = UiBuilder::new().max_rect(area).id_salt((name, "text"));
        let shown = ui.scope_builder(builder, |ui| {
            let mut scroll = egui::ScrollArea::both().auto_shrink(false);
            if let Some(offset) = self.scroll_to.take() {
                scroll = scroll.vertical_scroll_offset(offset);
            }
            scroll.show_viewport(ui, |ui, view| {
                self.show_text(ui, id, name, view.size(), text, p)
            })
        });
        let shown = shown.inner;
        self.offset = shown.state.clamped_offset().y;
        let spare = (shown.content_size.y - shown.inner_rect.height()).max(0.0);

        self.show_gutter(ui, gutter, digit, p);
        if map.width() > 0.0 {
            let mark = |problem: &Problem| {
                let line = self.cache.line_of(problem.range.start);
                (line, problem.tone.colour(*p))
            };
            let view = minimap::View {
                text: &self.cache.text,
                lines: &self.cache.lines,
                spans: &self.cache.spans,
                marks: self.problems.iter().map(mark).collect(),
                offset: self.offset,
                visible: shown.inner_rect.height(),
                content: shown.content_size.y,
            };
            self.scroll_to = minimap::show(ui, map, &view, p);
        }
        // The wheel works over the numbers and the map as well.
        let over = |rect| ui.rect_contains_pointer(rect);
        if over(gutter) || (map.width() > 0.0 && over(map)) {
            let wheel = ui.input(|i| i.smooth_scroll_delta().y);
            if wheel != 0.0 {
                self.scroll_to = Some((self.offset - wheel).clamp(0.0, spare));
            }
        }
        if self.scroll_to.is_some() {
            ui.ctx().request_repaint();
        }
        shown.inner
    }

    fn show_text(
        &mut self,
        ui: &mut Ui,
        id: Id,
        name: &str,
        view: Vec2,
        text: &mut String,
        p: &Palette,
    ) -> Response {
        let selection = &mut ui.visuals_mut().selection;
        selection.bg_fill = p.background.lerp_to_gamma(p.accent, 0.24);
        selection.stroke.color = p.text;
        // Filled once it is known where everything is.
        let back = ui.painter().add(Shape::Noop);

        let (language, cache) = (self.language, &mut self.cache);
        let galley = ui.fonts_mut(|f| f.layout_job(cache.job.clone()));
        let height = (cache.lines.len() as f32 * LINE).max(view.y);
        // Room for what is typed in this frame.
        let size = vec2((galley.size().x + 80.0).max(view.x), height);
        let mut layouter = |ui: &Ui, text: &dyn TextBuffer, _: f32| -> Arc<Galley> {
            cache.refresh(text.as_str(), language, p);
            ui.fonts_mut(|f| f.layout_job(cache.job.clone()))
        };
        let copy = self.read_only.then(|| text.clone());
        let mut fixed = copy.as_deref().unwrap_or_default();
        let buffer: &mut dyn TextBuffer = if self.read_only { &mut fixed } else { text };
        let margin = egui::Margin {
            left: PAD as i8,
            ..egui::Margin::ZERO
        };
        let output = egui::TextEdit::multiline(buffer)
            .id(id)
            .code_editor()
            .frame(egui::Frame::NONE.inner_margin(margin))
            .min_size(size)
            .layouter(&mut layouter)
            .show(ui);
        if let Some(range) = output.cursor_range {
            let text = &self.cache.text;
            self.selection = Selection {
                anchor: byte_at(text, range.secondary),
                head: byte_at(text, range.primary),
            };
        }
        let (galley, origin) = (&output.galley, output.galley_pos);
        if std::mem::take(&mut self.follow) {
            let head = self.selection.head;
            let caret = self.cache.rects(galley, origin, &(head..head));
            if let Some(caret) = caret.first() {
                ui.scroll_to_rect(caret.expand2(vec2(40.0, 2.0 * LINE)), None);
            }
        }
        let mut response = output.response.response;
        let shapes = self.backdrop(ui, galley, origin, p);
        ui.painter().set(back, Shape::Vec(shapes));
        let enabled = ui.is_enabled();
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::MultilineTextInput, enabled, name);
            info.current_text_value = Some(self.cache.text.clone());
            info
        });

        let pointer = ui.input(|i| i.pointer.hover_pos());
        let clip = ui.clip_rect();
        for problem in &self.problems {
            for rect in self.cache.rects(galley, origin, &problem.range) {
                let rect = rect.with_max_x(rect.right().max(rect.left() + 8.0));
                if !clip.intersects(rect) {
                    continue;
                }
                squiggle(ui, rect, problem.tone.colour(*p));
                if pointer.is_some_and(|at| rect.contains(at)) {
                    response = response.on_hover_text_at_pointer(&problem.message);
                }
            }
        }
        response
    }

    /// What lies behind the text.
    fn backdrop(&self, ui: &Ui, galley: &Galley, origin: Pos2, p: &Palette) -> Vec<Shape> {
        let clip = ui.clip_rect();
        let cache = &self.cache;
        let mut shapes = Vec::new();
        let first = ((clip.top() - origin.y) / LINE).max(0.0) as usize;
        let last =
            (((clip.bottom() - origin.y) / LINE).max(0.0) as usize + 1).min(cache.lines.len());
        let current = cache.line_of(self.selection.head);
        if self.selection.is_empty() {
            let top = origin.y + current as f32 * LINE;
            let line = Rect::from_x_y_ranges(clip.x_range(), top..=top + LINE);
            shapes.push(Shape::rect_filled(line, 0, p.hover));
        }

        let step = ui.fonts_mut(|f| f.glyph_width(&font(), ' ')) * self.unit.len().max(4) as f32;
        for line in first..last {
            let top = origin.y + line as f32 * LINE;
            for level in 1..self.depth(line) {
                let x = origin.x + (level as f32 * step).round() + 0.5;
                let ends = [pos2(x, top), pos2(x, top + LINE)];
                shapes.push(Shape::line_segment(ends, Stroke::new(1.0, p.row_line)));
            }
            if self.depth(line) > 0 {
                let ends = [pos2(origin.x + 0.5, top), pos2(origin.x + 0.5, top + LINE)];
                shapes.push(Shape::line_segment(ends, Stroke::new(1.0, p.row_line)));
            }
        }

        let selected = self.selection.range();
        let mut mark = |range: &Range<usize>, strong: bool| {
            for rect in cache.rects(galley, origin, range) {
                if clip.intersects(rect) {
                    let rect = rect.shrink2(vec2(0.0, 1.0));
                    let fill = p.warning.gamma_multiply(if strong { 0.45 } else { 0.18 });
                    shapes.push(Shape::rect_filled(rect, 3, fill));
                }
            }
        };
        if let Some((needle, match_case)) = self.bar.as_ref().and_then(Bar::needle) {
            for range in change::find(&cache.text, needle, match_case) {
                mark(&range, range == selected);
            }
        } else {
            // The same word elsewhere.
            let word = &cache.text[selected.clone()];
            let whole = word.chars().all(|c| c.is_alphanumeric() || c == '_');
            if word.len() > 1 && whole {
                for range in change::find(&cache.text, word, true) {
                    mark(&range, false);
                }
            }
        }
        if self.selection.is_empty()
            && let Some(pair) = language::bracket_pair(&cache.text, &cache.spans, selected.start)
        {
            for at in pair {
                for rect in cache.rects(galley, origin, &(at..at + 1)) {
                    let rect = rect.shrink2(vec2(0.0, 1.0));
                    let line = Stroke::new(1.0, p.text3);
                    shapes.push(Shape::rect_stroke(rect, 3, line, StrokeKind::Inside));
                }
            }
        }
        shapes
    }

    /// Steps of indentation. An empty line continues what is around it.
    fn depth(&self, line: usize) -> usize {
        let columns = |line: usize| {
            let text = &self.cache.text[self.cache.line(line)];
            let blank = text.trim().is_empty();
            let lead = text.bytes().take_while(|b| b" \t".contains(b));
            (!blank).then(|| lead.map(|b| if b == b'\t' { 4 } else { 1 }).sum::<usize>())
        };
        let found = columns(line).unwrap_or_else(|| {
            let above = (0..line).rev().take(200).find_map(columns).unwrap_or(0);
            let below = (line + 1..self.cache.lines.len())
                .take(200)
                .find_map(columns);
            above.min(below.unwrap_or(0))
        });
        found.div_ceil(if self.unit == "\t" {
            4
        } else {
            self.unit.len().max(1)
        })
    }

    fn show_gutter(&mut self, ui: &mut Ui, rect: Rect, digit: f32, p: &Palette) {
        let id = ui.scope_id().with("line numbers");
        let response = ui.interact(rect, id, Sense::CLICK);
        response.widget_info(|| WidgetInfo::labeled(Role::Group, true, "Line numbers"));
        let painter = ui.painter_at(rect);
        let current = self.cache.line_of(self.selection.head);
        let first = (self.offset / LINE) as usize;
        let last = (first + (rect.height() / LINE) as usize + 2).min(self.cache.lines.len());
        for line in first..last {
            let y = rect.top() + line as f32 * LINE - self.offset;
            let colour = if line == current {
                painter.rect_filled(
                    Rect::from_x_y_ranges(rect.x_range(), y..=y + LINE),
                    0,
                    p.hover,
                );
                p.text
            } else {
                p.text3.gamma_multiply(0.8)
            };
            let at = pos2(rect.right() - 2.0 * digit, y + LINE / 2.0);
            let number = (line + 1).to_string();
            painter.text(at, Align2::RIGHT_CENTER, number, font(), colour);
        }
        for problem in &self.problems {
            let line = self.cache.line_of(problem.range.start);
            let y = rect.top() + (line as f32 + 0.5) * LINE - self.offset;
            painter.circle_filled(pos2(rect.left() + 9.0, y), 3.0, problem.tone.colour(*p));
        }
        if response.clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            let line = ((at.y - rect.top() + self.offset) / LINE) as usize;
            let line = self.cache.line(line.min(self.cache.lines.len() - 1));
            self.select(Selection {
                anchor: line.start,
                head: line.end,
            });
            ui.ctx().request_repaint();
        }
    }

    fn show_status(&mut self, ui: &mut Ui, rect: Rect, p: &Palette) {
        ui.painter().rect_filled(rect, 0, p.surface);
        ui.painter()
            .hline(rect.x_range(), rect.top() + 0.5, (1.0, p.border));
        let y = rect.center().y;
        let font = Type::Secondary.font();
        let line = self.cache.line_of(self.selection.head);
        let column = self.cache.text[self.cache.lines[line]..self.selection.head]
            .chars()
            .count();
        let mut place = format!("Ln {}, Col {}", line + 1, column + 1);
        let selected = self.cache.text[self.selection.range()].chars().count();
        if selected > 0 {
            place = format!("{place} ({selected} selected)");
        }
        let unit = match self.unit {
            "\t" => "Tabs".to_owned(),
            unit => format!("Spaces: {}", unit.len()),
        };
        let words = format!("{place}      {unit}      {}", self.language.name);
        let right = ui.painter().text(
            pos2(rect.right() - 12.0, y),
            Align2::RIGHT_CENTER,
            words,
            font,
            p.text3,
        );
        let Some(first) = self.problems.first().cloned() else {
            return;
        };
        let more = match self.problems.len() {
            1 => String::new(),
            count => format!(" (1 of {count})"),
        };
        let area = Rect::from_min_max(rect.min, pos2(right.left() - 16.0, rect.bottom()));
        let id = ui.scope_id().with("first problem");
        let response = ui.interact(area, id, Sense::click());
        let words = format!("{}{more}", first.message);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &words));
        let colour = first.tone.colour(*p);
        icons::paint(
            ui.painter(),
            Icon::Warn,
            pos2(rect.left() + 18.0, y),
            14.0,
            colour,
        );
        let at = pos2(rect.left() + 32.0, y);
        let room = area.width() - 32.0;
        widgets::line(
            ui.painter(),
            at,
            Align2::LEFT_CENTER,
            room,
            &words,
            Type::Secondary,
            colour,
        );
        widgets::focus_ring(ui, &response, theme::RADIUS_CHECKBOX);
        if response.clicked() {
            self.select(Selection::at(first.range.start));
        }
    }
}

fn squiggle(ui: &Ui, rect: Rect, colour: egui::Color32) {
    let y = rect.bottom() - 3.0;
    let steps = ((rect.width() / 2.0).ceil() as usize).clamp(2, 400);
    let point = |n: usize| {
        let up = if n.is_multiple_of(2) { 1.0 } else { -1.0 };
        pos2(rect.left() + n as f32 * 2.0, y + up)
    };
    let points: Vec<Pos2> = (0..=steps).map(point).collect();
    ui.painter()
        .add(Shape::line(points, Stroke::new(1.0, colour)));
}
