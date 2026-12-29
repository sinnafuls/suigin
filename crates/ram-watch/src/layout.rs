//! Where client windows go. Rectangles are physical pixels; monitors are work
//! areas, primary first.

use ram_core::account::AccountId;
use ram_core::groups::FitScreen;
use ram_core::instance::{ProcessKey, WatchRules, WindowRect};
use ram_core::system::{SystemSettings, WindowSize};
use time::OffsetDateTime;

use crate::rules::START_GRACE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spread {
    /// All on one monitor. An index that no longer exists means the primary.
    Monitor(usize),
    All,
}

/// Wider gaps are cut to this.
const MAX_GAP: u32 = 500;

/// How the grid is laid out, from the settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grid {
    pub per_row: Option<u32>,
    pub gap: u32,
    /// Windows keep this size instead of filling their cell.
    pub size: Option<WindowSize>,
}

impl From<&SystemSettings> for Grid {
    fn from(settings: &SystemSettings) -> Self {
        Self {
            per_row: settings.per_row,
            gap: settings.gap,
            size: settings.window_size,
        }
    }
}

/// `count` tiles that fill `area`, row by row. The last row may be short.
pub fn grid(area: WindowRect, count: usize) -> Vec<WindowRect> {
    tile(area, count, Grid::default())
}

fn tile(area: WindowRect, count: usize, how: Grid) -> Vec<WindowRect> {
    if count == 0 {
        return Vec::new();
    }
    let how = Grid {
        gap: how.gap.min(MAX_GAP),
        ..how
    };
    if let Some(size) = how.size {
        return fixed(area, count, how, size);
    }
    let columns = match how.per_row.filter(|&n| n > 0) {
        Some(n) => (n as usize).min(count),
        None => {
            let root = count.isqrt();
            root + usize::from(root * root < count)
        }
    };
    let rows = count.div_ceil(columns);
    // Edges are computed, not sizes, so rounding leaves no gaps of its own.
    // Each cell ends one gap early; the area is widened by one to make up.
    let edge = |size: u32, index: usize, of: usize| {
        (u64::from(size) + u64::from(how.gap)) * index as u64 / of as u64
    };
    let side = |from: u64, to: u64| (to - from).saturating_sub(how.gap.into()).max(1) as u32;
    (0..count)
        .map(|i| {
            let (column, row) = (i % columns, i / columns);
            let left = edge(area.width, column, columns);
            let top = edge(area.height, row, rows);
            WindowRect {
                x: area.x.saturating_add_unsigned(left as u32),
                y: area.y.saturating_add_unsigned(top as u32),
                width: side(left, edge(area.width, column + 1, columns)),
                height: side(top, edge(area.height, row + 1, rows)),
            }
        })
        .collect()
}

/// Windows of one size, side by side where they fit and evenly overlapping
/// where they do not, so that every one stays on the monitor.
fn fixed(area: WindowRect, count: usize, how: Grid, size: WindowSize) -> Vec<WindowRect> {
    let width = size.width.clamp(1, area.width.max(1));
    let height = size.height.clamp(1, area.height.max(1));
    let fit = (area.width + how.gap) / (width + how.gap);
    let columns = how.per_row.filter(|&n| n > 0).unwrap_or(fit);
    let columns = (columns.max(1) as usize).min(count);
    let rows = count.div_ceil(columns);
    let step = |room: u32, size: u32, of: usize| match of {
        0 | 1 => 0,
        _ => (u64::from(size) + u64::from(how.gap))
            .min(u64::from(room.saturating_sub(size)) / (of as u64 - 1)),
    };
    let right = step(area.width, width, columns);
    let down = step(area.height, height, rows);
    (0..count)
        .map(|i| WindowRect {
            x: area
                .x
                .saturating_add_unsigned((right * (i % columns) as u64) as u32),
            y: area
                .y
                .saturating_add_unsigned((down * (i / columns) as u64) as u32),
            width,
            height,
        })
        .collect()
}

/// One rectangle per window; empty when there is no monitor.
pub fn arrange(monitors: &[WindowRect], count: usize, spread: Spread) -> Vec<WindowRect> {
    arrange_as(monitors, count, spread, Grid::default())
}

/// As [`arrange`], with the grid the settings describe.
pub fn arrange_as(
    monitors: &[WindowRect],
    count: usize,
    spread: Spread,
    how: Grid,
) -> Vec<WindowRect> {
    share(monitors, count, spread, |area, count| {
        tile(area, count, how)
    })
}

/// `count` windows shared out over the monitors, each laid out by `tiles`.
fn share(
    monitors: &[WindowRect],
    count: usize,
    spread: Spread,
    tiles: impl Fn(WindowRect, usize) -> Vec<WindowRect>,
) -> Vec<WindowRect> {
    match spread {
        Spread::Monitor(index) => monitors
            .get(index)
            .or(monitors.first())
            .map_or_else(Vec::new, |&area| tiles(area, count)),
        Spread::All => monitors
            .iter()
            .enumerate()
            .flat_map(|(i, &area)| {
                let extra = usize::from(i < count % monitors.len());
                tiles(area, count / monitors.len() + extra)
            })
            .collect(),
    }
}

/// The tiles of a group that fits its windows to the screen.
pub fn fit(monitors: &[WindowRect], count: usize, how: FitScreen, gap: u32) -> Vec<WindowRect> {
    let spread = how.monitor.map_or(Spread::All, Spread::Monitor);
    let gap = gap.min(MAX_GAP);
    share(monitors, count, spread, |area, count| {
        squares(area, count, how.per_row, gap)
    })
}

/// Squares from left to right, then down. A row holds `per_row` of them, also
/// when there are fewer, and all shrink when the rows would not fit below each
/// other.
fn squares(area: WindowRect, count: usize, per_row: Option<u32>, gap: u32) -> Vec<WindowRect> {
    let side = |columns: usize| {
        let share = |room: u32, of: usize| {
            ((u64::from(room) + u64::from(gap)) / of as u64).saturating_sub(gap.into())
        };
        share(area.width, columns)
            .min(share(area.height, count.div_ceil(columns).max(1)))
            .max(1) as u32
    };
    let columns = match per_row.filter(|&n| n > 0) {
        Some(n) => n as usize,
        None => (1..=count).max_by_key(|&n| side(n)).unwrap_or(1),
    };
    let side = side(columns);
    let step = |index: usize| (u64::from(side) + u64::from(gap)) * index as u64;
    (0..count)
        .map(|i| WindowRect {
            x: area.x.saturating_add_unsigned(step(i % columns) as u32),
            y: area.y.saturating_add_unsigned(step(i / columns) as u32),
            width: side,
            height: side,
        })
        .collect()
}

fn overlap(a: WindowRect, b: WindowRect) -> u64 {
    let side = |a: i32, a_size: u32, b: i32, b_size: u32| {
        let end = (i64::from(a) + i64::from(a_size)).min(i64::from(b) + i64::from(b_size));
        u64::try_from(end - i64::from(a.max(b))).unwrap_or(0)
    };
    side(a.x, a.width, b.x, b.width) * side(a.y, a.height, b.y, b.height)
}

/// False for a minimised window, which sits far off every monitor.
pub fn on_screen(window: WindowRect, monitors: &[WindowRect]) -> bool {
    monitors.iter().any(|&m| overlap(window, m) > 0)
}

/// Squared distance between centres, doubled to stay in integers.
fn distance(a: WindowRect, b: WindowRect) -> i128 {
    let centre = |start: i32, size: u32| 2 * i128::from(start) + i128::from(size);
    let dx = centre(a.x, a.width) - centre(b.x, b.width);
    let dy = centre(a.y, a.height) - centre(b.y, b.height);
    dx * dx + dy * dy
}

/// A saved position moved, and shrunk if need be, to lie wholly on the monitor
/// it mostly covers, or else the nearest one. `None` without monitors.
pub fn clamp(saved: WindowRect, monitors: &[WindowRect]) -> Option<WindowRect> {
    let home = monitors
        .iter()
        .copied()
        .min_by_key(|&m| (std::cmp::Reverse(overlap(saved, m)), distance(saved, m)))?;
    let fit = |at: i32, size: u32, start: i32, room: u32| {
        let size = size.min(room);
        let last = start.saturating_add_unsigned(room - size);
        (at.clamp(start, last), size)
    };
    let (x, width) = fit(saved.x, saved.width, home.x, home.width);
    let (y, height) = fit(saved.y, saved.height, home.y, home.height);
    Some(WindowRect {
        x,
        y,
        width,
        height,
    })
}

/// Where a window of `current` goes to get `size`: the same corner, kept on its
/// monitor. `None` when nothing should change: a minimised window sits far off
/// every monitor.
pub fn resized(
    current: WindowRect,
    size: WindowSize,
    monitors: &[WindowRect],
) -> Option<WindowRect> {
    if !on_screen(current, monitors) {
        return None;
    }
    let wanted = WindowRect {
        width: size.width,
        height: size.height,
        ..current
    };
    clamp(wanted, monitors).filter(|&found| found != current)
}

/// A client window that might be worth remembering.
#[derive(Clone, Copy, Debug)]
pub struct WindowSeen {
    pub account: AccountId,
    pub process: ProcessKey,
    pub is_tray: bool,
    pub rect: WindowRect,
    pub saved: Option<WindowRect>,
}

/// The positions to save: changed ones of settled clients that are on screen.
/// A minimised window sits far off every monitor and so is skipped.
pub fn to_remember(
    rules: &WatchRules,
    monitors: &[WindowRect],
    windows: &[WindowSeen],
    now: OffsetDateTime,
) -> Vec<(AccountId, WindowRect)> {
    if !rules.remember_windows {
        return Vec::new();
    }
    windows
        .iter()
        .filter(|w| !w.is_tray && w.saved != Some(w.rect))
        .filter(|w| now - crate::process_started_at(w.process) >= START_GRACE)
        .filter(|w| monitors.iter().any(|&m| overlap(w.rect, m) > 0))
        .map(|w| (w.account, w.rect))
        .collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use time::macros::datetime;

    use super::*;
    use crate::testing::key;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> WindowRect {
        WindowRect {
            x,
            y,
            width,
            height,
        }
    }

    fn monitors() -> [WindowRect; 3] {
        [
            rect(0, 0, 1920, 1040),
            rect(-2560, -300, 2560, 1400),
            rect(0, -1080, 1920, 1080),
        ]
    }

    #[test]
    fn grid_on_a_negative_monitor() {
        let tiles = arrange(&monitors(), 5, Spread::Monitor(1));
        assert_eq!(tiles.len(), 5);
        assert_eq!(tiles[0], rect(-2560, -300, 853, 700));
        assert_eq!(tiles[2], rect(-854, -300, 854, 700));
        assert_eq!(tiles[3], rect(-2560, 400, 853, 700));
        assert_eq!(arrange(&monitors(), 1, Spread::Monitor(9)), [monitors()[0]]);
    }

    #[test]
    fn spread_over_all_monitors() {
        let tiles = arrange(&monitors(), 7, Spread::All);
        let on = |m| tiles.iter().filter(|&&t| overlap(t, m) > 0).count();
        assert_eq!(monitors().map(on), [3, 2, 2]);
        assert!(arrange(&[], 3, Spread::All).is_empty());
        assert!(arrange(&monitors(), 0, Spread::All).is_empty());
    }

    #[test]
    fn saved_positions_come_back_on_screen() {
        let all = monitors();
        let inside = rect(-2000, 0, 800, 600);
        assert_eq!(clamp(inside, &all), Some(inside));
        // From a monitor that is gone, to the right of the primary.
        assert_eq!(
            clamp(rect(5000, 100, 800, 600), &all),
            Some(rect(1120, 100, 800, 600))
        );
        assert_eq!(clamp(rect(-9000, -9000, 4000, 4000), &all), Some(all[1]));
        assert_eq!(clamp(inside, &[]), None);
    }

    #[test]
    fn which_positions_are_remembered() {
        let now = datetime!(2026-12-27 12:00 UTC);
        let moved = WindowSeen {
            account: AccountId::random(),
            process: key(1, now - time::Duration::minutes(5)),
            is_tray: false,
            rect: rect(-100, 0, 800, 600),
            saved: None,
        };
        let minimised = WindowSeen {
            rect: rect(-32000, -32000, 160, 28),
            ..moved
        };
        let unchanged = WindowSeen {
            saved: Some(moved.rect),
            ..moved
        };
        let tray = WindowSeen {
            is_tray: true,
            ..moved
        };
        let new = WindowSeen {
            process: key(2, now),
            ..moved
        };
        let rules = WatchRules {
            remember_windows: true,
            ..WatchRules::default()
        };
        let all = [minimised, unchanged, tray, new, moved];
        assert_eq!(
            to_remember(&rules, &monitors(), &all, now),
            [(moved.account, moved.rect)]
        );
        assert!(to_remember(&WatchRules::default(), &monitors(), &all, now).is_empty());
    }

    proptest! {
        #[test]
        fn clamped_windows_are_always_inside_a_monitor(
            x in any::<i32>(), y in any::<i32>(), width in any::<u32>(), height in any::<u32>(),
        ) {
            let found = clamp(rect(x, y, width, height), &monitors()).unwrap();
            // Bound first: prop_assert takes braces in its condition for a format.
            let area = u64::from(found.width) * u64::from(found.height);
            let inside = monitors().iter().any(|&m| overlap(found, m) == area);
            prop_assert!(inside);
        }
    }
}

#[cfg(test)]
#[path = "grid_tests.rs"]
mod grid_tests;
