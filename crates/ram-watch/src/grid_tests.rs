//! The grid with windows per row, a gap and a fixed size.

use ram_core::instance::WindowRect;
use ram_core::system::WindowSize;

use super::*;

fn screen(width: u32, height: u32) -> WindowRect {
    WindowRect {
        x: 0,
        y: 0,
        width,
        height: height - 40,
    }
}

fn inside(area: WindowRect, tile: WindowRect) -> bool {
    tile.x >= area.x
        && tile.y >= area.y
        && i64::from(tile.x) + i64::from(tile.width) <= i64::from(area.x) + i64::from(area.width)
        && i64::from(tile.y) + i64::from(tile.height) <= i64::from(area.y) + i64::from(area.height)
}

#[test]
fn every_window_stays_on_the_monitor_with_the_gap_between() {
    for area in [screen(1920, 1080), screen(3840, 2160)] {
        for count in [1usize, 10, 11, 30] {
            for (per_row, gap) in [(None, 0), (None, 8), (Some(5), 8), (Some(1), 0)] {
                let how = Grid {
                    per_row,
                    gap,
                    size: None,
                };
                let tiles = arrange_as(&[area], count, Spread::All, how);
                assert_eq!(tiles.len(), count);
                let all_inside = tiles.iter().all(|&t| inside(area, t));
                assert!(all_inside, "{area:?} {count} {how:?}");
                for (at, a) in tiles.iter().enumerate() {
                    for b in &tiles[at + 1..] {
                        assert_eq!(overlap(*a, *b), 0, "{area:?} {count} {how:?}");
                    }
                }
                let columns = per_row.map_or_else(
                    || (1..=count).find(|c| c * c >= count).unwrap(),
                    |n| (n as usize).min(count),
                );
                let first_row = tiles.iter().filter(|t| t.y == area.y).count();
                assert_eq!(first_row, columns);
                if columns > 1 {
                    let right = tiles[0].x + tiles[0].width as i32;
                    assert_eq!(tiles[1].x - right, gap as i32);
                }
                // The last column reaches the edge.
                let last = tiles[columns - 1];
                assert_eq!(last.x + last.width as i32, area.width as i32);
            }
        }
    }
}

#[test]
fn a_fixed_size_is_kept_and_windows_overlap_rather_than_leave() {
    let how = Grid {
        per_row: None,
        gap: 10,
        size: Some(WindowSize {
            width: 800,
            height: 600,
        }),
    };
    for area in [screen(1920, 1080), screen(3840, 2160)] {
        for count in [1, 10, 11, 30] {
            let tiles = arrange_as(&[area], count, Spread::All, how);
            assert_eq!(tiles.len(), count);
            for tile in &tiles {
                assert_eq!((tile.width, tile.height), (800, 600));
                assert!(inside(area, *tile), "{area:?} {count} {tile:?}");
            }
        }
    }
    // Where they fit they do not overlap.
    let tiles = arrange_as(&[screen(3840, 2160)], 4, Spread::All, how);
    assert_eq!(tiles[1].x, 810);
    assert!(tiles.iter().all(|t| t.y == 0));
}

#[test]
fn only_a_window_on_a_monitor_is_resized() {
    let area = screen(1920, 1080);
    let size = WindowSize {
        width: 640,
        height: 480,
    };
    let window = WindowRect {
        x: 1800,
        y: 100,
        width: 320,
        height: 240,
    };
    let to = resized(window, size, &[area]).unwrap();
    assert_eq!((to.width, to.height), (640, 480));
    assert!(inside(area, to));
    let minimised = WindowRect {
        x: -32000,
        y: -32000,
        ..window
    };
    assert_eq!(resized(minimised, size, &[area]), None);
}

#[test]
fn fitted_windows_are_square_and_fill_a_row_first() {
    for area in [screen(1920, 1080), screen(3840, 2160)] {
        for count in 1..=30 {
            for per_row in [None, Some(1), Some(3), Some(6)] {
                let how = FitScreen {
                    monitor: Some(0),
                    per_row,
                };
                let tiles = fit(&[area], count, how, 4);
                assert_eq!(tiles.len(), count);
                for (at, tile) in tiles.iter().enumerate() {
                    assert_eq!(tile.width, tile.height);
                    assert!(inside(area, *tile), "{count} {per_row:?} {tile:?}");
                    assert!(tiles[at + 1..].iter().all(|b| overlap(*tile, *b) == 0));
                }
                if let Some(n) = per_row {
                    let top = tiles.iter().filter(|t| t.y == area.y).count();
                    assert_eq!(top, count.min(n as usize));
                }
            }
        }
    }
}

#[test]
fn six_in_a_row_go_left_to_right_then_down() {
    let how = FitScreen {
        monitor: None,
        per_row: Some(6),
    };
    let tiles = fit(&[screen(1920, 1080)], 7, how, 0);
    let at: Vec<_> = tiles.iter().map(|t| (t.x, t.y, t.width)).collect();
    assert_eq!(at[..2], [(0, 0, 320), (320, 0, 320)]);
    assert_eq!(at[5..], [(1600, 0, 320), (0, 320, 320)]);
}
