//! Changes to a text and its selection. All positions are bytes.

use std::ops::Range;

use super::language::Language;

/// From where the selection was started to where the cursor is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn at(position: usize) -> Self {
        Self {
            anchor: position,
            head: position,
        }
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    fn map(self, f: impl Fn(usize) -> usize) -> Self {
        Self {
            anchor: f(self.anchor),
            head: f(self.head),
        }
    }
}

pub(super) fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |n| n + 1)
}

pub(super) fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |n| at + n)
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The whole lines the selection touches, without the last line break. A line
/// of which only the start is reached does not count.
fn block(text: &str, selection: Selection) -> Range<usize> {
    let range = selection.range();
    let last = if range.end > range.start && line_start(text, range.end) == range.end {
        range.end - 1
    } else {
        range.end
    };
    line_start(text, range.start)..line_end(text, last)
}

/// The start of each line in `block`.
fn starts(text: &str, block: &Range<usize>) -> Vec<usize> {
    let breaks = text[block.clone()].match_indices('\n');
    std::iter::once(block.start)
        .chain(breaks.map(|(n, _)| block.start + n + 1))
        .collect()
}

/// Puts `insert` in place of `remove` bytes at `at`, for each in ascending
/// order, and moves the selection along.
fn splice(text: &mut String, selection: &mut Selection, changes: &[(usize, usize, &str)]) {
    *selection = selection.map(|position| {
        let mut moved = position;
        for &(at, remove, insert) in changes {
            if position >= at {
                moved = moved + insert.len() - remove.min(position - at);
            }
        }
        moved
    });
    for &(at, remove, insert) in changes.iter().rev() {
        text.replace_range(at..at + remove, insert);
    }
}

/// Types over the selection.
pub(super) fn insert(text: &mut String, selection: &mut Selection, new: &str) {
    let range = selection.range();
    text.replace_range(range.clone(), new);
    *selection = Selection::at(range.start + new.len());
}

fn partner(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

/// Types text, closing brackets and quotes as they are opened.
pub(super) fn type_text(
    text: &mut String,
    selection: &mut Selection,
    new: &str,
    language: &Language,
) {
    let mut chars = new.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        insert(text, selection, new);
        return;
    };
    let range = selection.range();
    let after = text[range.end..].chars().next();
    let quote = language.quotes_with(c);
    let close = partner(c).or(quote.then_some(c));
    if !selection.is_empty() {
        let Some(close) = close else {
            insert(text, selection, new);
            return;
        };
        text.insert(range.end, close);
        text.insert(range.start, c);
        *selection = selection.map(|p| p + c.len_utf8());
        return;
    }
    // Over the bracket or quote that is already there.
    if after == Some(c) && (quote || ")]}".contains(c)) {
        *selection = Selection::at(range.end + c.len_utf8());
        return;
    }
    let room = after.is_none_or(|a| a.is_whitespace() || ")]},;".contains(a));
    let before = text[..range.start].chars().next_back();
    let joined = quote && before.is_some_and(|b| b.is_alphanumeric() || b == c || b == '\\');
    insert(text, selection, new);
    if let Some(close) = close.filter(|_| room && !joined) {
        text.insert(selection.head, close);
    }
}

/// A new line as deep as this one, or deeper after a bracket.
pub(super) fn new_line(
    text: &mut String,
    selection: &mut Selection,
    unit: &str,
    language: &Language,
) {
    let range = selection.range();
    let before = &text[line_start(text, range.start)..range.start];
    let indent = indent_of(before).to_owned();
    let last = before.trim_end().chars().next_back();
    let close = last.and_then(partner);
    let deeper = close.is_some() || last.is_some_and(|c| language.deeper.contains(c));
    let mut new = format!("\n{indent}");
    if deeper {
        new.push_str(unit);
    }
    let split = close.is_some() && text[range.end..].chars().next() == close;
    insert(text, selection, &new);
    if split {
        text.insert_str(selection.head, &format!("\n{indent}"));
    }
}

/// Backspace where it takes more than one character: both halves of an empty
/// pair, or a step of indentation. Returns false when it is an ordinary one.
pub(super) fn backspace(
    text: &mut String,
    selection: &mut Selection,
    unit: &str,
    language: &Language,
) -> bool {
    if !selection.is_empty() {
        return false;
    }
    let at = selection.head;
    let before = &text[line_start(text, at)..at];
    if let Some(open) = before.chars().next_back() {
        let close = partner(open).or(language.quotes_with(open).then_some(open));
        if close.is_some() && text[at..].chars().next() == close {
            text.replace_range(at - open.len_utf8()..at + open.len_utf8(), "");
            *selection = Selection::at(at - open.len_utf8());
            return true;
        }
    }
    let spaces = before.len();
    if spaces < 2 || !before.bytes().all(|b| b == b' ') || !unit.starts_with(' ') {
        return false;
    }
    let remove = (spaces - 1) % unit.len() + 1;
    text.replace_range(at - remove..at, "");
    *selection = Selection::at(at - remove);
    true
}

pub(super) fn indent(text: &mut String, selection: &mut Selection, unit: &str) {
    let lines = starts(text, &block(text, *selection));
    let filled = lines.iter().filter(|&&at| line_end(text, at) > at);
    let changes: Vec<_> = filled.map(|&at| (at, 0, unit)).collect();
    splice(text, selection, &changes);
}

pub(super) fn outdent(text: &mut String, selection: &mut Selection, unit: &str) {
    let lines = starts(text, &block(text, *selection));
    let depth = |at: usize| {
        let line = &text[at..];
        if line.starts_with('\t') {
            return 1;
        }
        line.bytes()
            .take(unit.len())
            .take_while(|b| *b == b' ')
            .count()
    };
    let changes: Vec<_> = lines.iter().map(|&at| (at, depth(at), "")).collect();
    splice(text, selection, &changes);
}

/// Comments the lines out, or back in when all of them are.
pub(super) fn toggle_comment(text: &mut String, selection: &mut Selection, mark: &str) {
    let lines = starts(text, &block(text, *selection));
    let filled: Vec<(usize, &str)> = lines
        .into_iter()
        .map(|at| (at, &text[at..line_end(text, at)]))
        .filter(|(_, line)| !line.trim().is_empty())
        .collect();
    let marked = |line: &str| line.trim_start().starts_with(mark);
    let spaced = format!("{mark} ");
    let depth = filled.iter().map(|(_, l)| indent_of(l).len()).min();
    let changes: Vec<(usize, usize, &str)> = if filled.iter().all(|(_, line)| marked(line)) {
        let remove = |(at, line): &(usize, &str)| {
            let rest = &line[indent_of(line).len()..];
            let length = mark.len() + usize::from(rest[mark.len()..].starts_with(' '));
            (at + line.len() - rest.len(), length, "")
        };
        filled.iter().map(remove).collect()
    } else {
        let add = |(at, _): &(usize, &str)| (at + depth.unwrap_or(0), 0, spaced.as_str());
        filled.iter().map(add).collect()
    };
    splice(text, selection, &changes);
}

/// Swaps the lines with the one above or below.
pub(super) fn move_lines(text: &mut String, selection: &mut Selection, down: bool) {
    let lines = block(text, *selection);
    let moved = text[lines.clone()].to_owned();
    if down {
        if lines.end == text.len() {
            return;
        }
        let next = lines.end + 1..line_end(text, lines.end + 1);
        let by = next.len() + 1;
        let new = format!("{}\n{moved}", &text[next.clone()]);
        text.replace_range(lines.start..next.end, &new);
        *selection = selection.map(|p| (p + by).min(text.len()));
    } else if lines.start > 0 {
        let above = line_start(text, lines.start - 1)..lines.start - 1;
        let by = above.len() + 1;
        let new = format!("{moved}\n{}", &text[above.clone()]);
        text.replace_range(above.start..lines.end, &new);
        *selection = selection.map(|p| p - by);
    }
}

/// Repeats the lines; the cursor goes to the lower copy.
pub(super) fn copy_lines(text: &mut String, selection: &mut Selection, down: bool) {
    let lines = block(text, *selection);
    let copy = format!("{}\n", &text[lines.clone()]);
    text.insert_str(lines.start, &copy);
    if down {
        *selection = selection.map(|p| p + copy.len());
    }
}

/// Takes the lines out and returns them with a line break.
pub(super) fn cut_lines(text: &mut String, selection: &mut Selection) -> String {
    let lines = block(text, *selection);
    let cut = format!("{}\n", &text[lines.clone()]);
    let end = (lines.end + 1).min(text.len());
    // The last line takes the break before it along.
    let start = if lines.end == text.len() {
        lines.start.saturating_sub(1)
    } else {
        lines.start
    };
    text.replace_range(start..end, "");
    *selection = Selection::at(line_start(text, start.min(text.len())));
    cut
}

/// Every place `needle` is found, without overlaps.
pub(super) fn find(text: &str, needle: &str, match_case: bool) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    if needle.is_empty() {
        return found;
    }
    if match_case {
        found.extend(text.match_indices(needle).map(|(n, s)| n..n + s.len()));
        return found;
    }
    let (bytes, needle) = (text.as_bytes(), needle.as_bytes());
    let mut at = 0;
    while at + needle.len() <= bytes.len() {
        if bytes[at..at + needle.len()].eq_ignore_ascii_case(needle) {
            found.push(at..at + needle.len());
            at += needle.len();
        } else {
            at += 1;
        }
    }
    found
}
