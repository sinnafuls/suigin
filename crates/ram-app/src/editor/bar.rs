//! The bar above the text: find, replace and go to line.

use eframe::egui::{
    self, Align, Id, Key, Layout, Modifiers, Rect, Response, Ui, UiBuilder, WidgetInfo,
    accesskit::Role,
};

use super::Editor;
use super::change::{self, Selection};
use crate::icons::Icon;
use crate::theme::Type;
use crate::widgets::{self, Button};

const ROW: f32 = 38.0;
const FIELD: f32 = 220.0;

pub(super) enum Bar {
    Find {
        needle: String,
        /// Shown when replacing.
        with: Option<String>,
        match_case: bool,
        /// Take the keyboard.
        fresh: bool,
    },
    Line {
        number: String,
        fresh: bool,
    },
}

fn field(ui: &mut Ui, name: &str, value: &mut String, fresh: bool) -> Response {
    let edit = egui::TextEdit::singleline(value)
        .hint_text(name)
        .desired_width(FIELD);
    let response = widgets::field(ui, edit);
    response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, name));
    if fresh {
        response.request_focus();
    }
    response
}

impl Bar {
    pub fn find(selected: &str, replace: bool) -> Self {
        let one_line = !selected.contains('\n');
        Self::Find {
            needle: if one_line { selected } else { "" }.to_owned(),
            with: replace.then(String::new),
            match_case: false,
            fresh: true,
        }
    }

    pub fn line() -> Self {
        Self::Line {
            number: String::new(),
            fresh: true,
        }
    }

    pub fn height(&self) -> f32 {
        match self {
            Self::Find { with: Some(_), .. } => 2.0 * ROW,
            _ => ROW,
        }
    }

    pub fn needle(&self) -> Option<(&str, bool)> {
        match self {
            Self::Find {
                needle, match_case, ..
            } => Some((needle, *match_case)),
            Self::Line { .. } => None,
        }
    }
}

impl Editor {
    /// Returns true when it changed the text.
    pub(super) fn show_bar(&mut self, ui: &mut Ui, id: Id, rect: Rect, text: &mut String) -> bool {
        let Some(mut bar) = self.bar.take() else {
            return false;
        };
        let p = widgets::palette(ui);
        ui.painter().rect_filled(rect, 0, p.surface);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, (1.0, p.border));
        let before = text.clone();
        let builder = UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(10.0, 0.0)))
            .id_salt("editor bar")
            .layout(Layout::top_down(Align::Min));
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let keep = ui
            .scope_builder(builder, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                match &mut bar {
                    Bar::Find { .. } => self.find_bar(ui, id, &mut bar, text),
                    Bar::Line { number, fresh } => self.line_bar(ui, number, fresh, text),
                }
            })
            .inner;
        if keep && !escape {
            self.bar = Some(bar);
        } else {
            self.select(self.selection);
        }
        *text != before
    }

    fn line_bar(&mut self, ui: &mut Ui, number: &mut String, fresh: &mut bool, text: &str) -> bool {
        let mut keep = true;
        row(ui, |ui| {
            let field = field(ui, "Go to line", number, std::mem::take(fresh));
            let count = text.lines().count().max(1);
            widgets::hint(ui, &format!("1 to {count}"));
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                if let Ok(line) = number.trim().parse::<usize>() {
                    let breaks = text.match_indices('\n').map(|(n, _)| n + 1);
                    let starts: Vec<usize> = std::iter::once(0).chain(breaks).collect();
                    let line = line.clamp(1, starts.len());
                    self.selection = Selection::at(starts[line - 1]);
                }
                keep = false;
            }
            keep &= !ui.add(Button::only(Icon::Close, "Close")).clicked();
        });
        keep
    }

    fn find_bar(&mut self, ui: &mut Ui, id: Id, bar: &mut Bar, text: &mut String) -> bool {
        let Bar::Find {
            needle,
            with,
            match_case,
            fresh,
        } = bar
        else {
            return false;
        };
        let mut keep = true;
        let found = change::find(text, needle, *match_case);
        let selected = self.selection.range();
        let current = found.iter().position(|range| *range == selected);
        let mut go: Option<bool> = None;
        row(ui, |ui| {
            let start = std::mem::take(fresh);
            let field = field(ui, "Find", needle, start);
            if field.changed() || (start && !needle.is_empty()) {
                let found = change::find(text, needle, *match_case);
                let next = found.iter().find(|r| r.start >= selected.start);
                if let Some(range) = next.or(found.first()) {
                    self.reveal(range);
                } else {
                    self.selection = Selection::at(selected.start);
                }
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                go = Some(!ui.input(|i| i.modifiers.shift));
                field.request_focus();
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F3)) {
                go = Some(true);
            }
            let words = match (needle.is_empty(), found.len(), current) {
                (true, ..) => String::new(),
                (_, 0, _) => "No results".to_owned(),
                (_, count, Some(at)) => format!("{} of {count}", at + 1),
                (_, count, None) => format!("{count} found"),
            };
            let size = egui::vec2(72.0, crate::theme::CONTROL);
            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(72.0);
                let colour = widgets::palette(ui).text3;
                ui.label(Type::Secondary.text(words).color(colour));
            });
            let case = Button::new("Aa").name("Match case");
            let case = if *match_case { case } else { case.quiet() };
            if ui.add(case).on_hover_text("Match case").clicked() {
                *match_case = !*match_case;
            }
            if ui.add(Button::only(Icon::Up, "Previous match")).clicked() {
                go = Some(false);
            }
            if ui.add(Button::only(Icon::Down, "Next match")).clicked() {
                go = Some(true);
            }
            keep &= !ui.add(Button::only(Icon::Close, "Close")).clicked();
        });
        if let Some(forward) = go {
            self.step(&found, forward);
        }
        let Some(with) = with else {
            return keep;
        };
        row(ui, |ui| {
            field(ui, "Replace with", with, false);
            let one = Button::new("Replace").enabled(!found.is_empty());
            if ui.add(one).clicked() {
                if let Some(range) = current.map(|at| found[at].clone()) {
                    let end = range.start + with.len();
                    self.edit(ui, id, text, true, |t, s| {
                        t.replace_range(range, with);
                        *s = Selection::at(end);
                    });
                }
                let found = change::find(text, needle, *match_case);
                self.step(&found, true);
            }
            let all = Button::new("Replace all").enabled(!found.is_empty());
            if ui.add(all).clicked() {
                self.edit(ui, id, text, true, |t, s| {
                    for range in found.iter().rev() {
                        t.replace_range(range.clone(), with);
                    }
                    let at = t.floor_char_boundary(s.range().start);
                    *s = Selection::at(at);
                });
            }
        });
        keep
    }

    fn reveal(&mut self, range: &std::ops::Range<usize>) {
        self.selection = Selection {
            anchor: range.start,
            head: range.end,
        };
        self.moved = true;
        self.follow = true;
    }

    /// To the match after or before the selection, around the ends.
    fn step(&mut self, found: &[std::ops::Range<usize>], forward: bool) {
        let here = self.selection.range();
        let next = if forward {
            let after = found.iter().find(|r| r.start >= here.end);
            after.or(found.first())
        } else {
            let before = found.iter().rev().find(|r| r.end <= here.start);
            before.or(found.last())
        };
        if let Some(range) = next {
            self.reveal(range);
        }
    }
}

fn row(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let size = egui::vec2(ui.available_width(), ROW);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_height(ROW);
        ui.spacing_mut().item_spacing.x = 6.0;
        content(ui);
    });
}
