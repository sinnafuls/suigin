//! Where the windows of a group's accounts open.

use std::sync::Arc;

use eframe::egui::{
    Align2, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, vec2,
};
use ram_core::AccountId;
use ram_core::groups::{FitScreen, GroupConfig};
use ram_core::instance::WindowRect;
use ram_engine::Spread;
use ram_watch::layout;

use super::super::running::hover_text;
use crate::app::App;
use crate::background::update;
use crate::icons::{self, Icon};
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Item, section, setting_row, switch};

/// What the preview shows and "Arrange now" does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    Grid,
    Spread,
    #[default]
    Saved,
}

/// Where `rect` is, in words: the monitor and the part of it.
pub(crate) fn place_words(rect: WindowRect, monitors: &[WindowRect]) -> String {
    let Some((at, area, shown)) = on_monitor(rect, monitors) else {
        return format!("{}, {}", rect.x, rect.y);
    };
    let third = |start: i32, size: u32, from: i32, room: u32, names: [&'static str; 3]| {
        if u64::from(size) * 3 >= u64::from(room) * 2 {
            return "";
        }
        let centre = i64::from(start - from) + i64::from(size / 2);
        let part = (centre * 3 / i64::from(room.max(1))).clamp(0, 2);
        names[part as usize]
    };
    let x = third(
        shown.x,
        shown.width,
        area.x,
        area.width,
        ["left", "middle", "right"],
    );
    let y = third(
        shown.y,
        shown.height,
        area.y,
        area.height,
        ["top", "middle", "bottom"],
    );
    let words = match (y, x) {
        ("", "") => "full".to_owned(),
        ("", one) | (one, "") => one.to_owned(),
        ("middle", "middle") => "middle".to_owned(),
        (y, x) => format!("{y} {x}"),
    };
    format!("{}, {words}", at + 1)
}

/// The monitor a window would open on, and the window as it would be there.
fn on_monitor(
    rect: WindowRect,
    monitors: &[WindowRect],
) -> Option<(usize, WindowRect, WindowRect)> {
    let shown = layout::clamp(rect, monitors)?;
    let inside = |m: &WindowRect| {
        shown.x >= m.x
            && shown.y >= m.y
            && i64::from(shown.x) + i64::from(shown.width) <= i64::from(m.x) + i64::from(m.width)
            && i64::from(shown.y) + i64::from(shown.height) <= i64::from(m.y) + i64::from(m.height)
    };
    let at = monitors.iter().position(inside)?;
    Some((at, monitors[at], shown))
}

impl App {
    fn arrange_group(&self, group: String, spread: Spread) {
        self.client_call(move |engine| async move {
            engine.arrange_group_windows(&group, spread).await
        });
    }

    /// Whether a client launched from the group is open.
    fn plays_for(&self, group: &str) -> bool {
        self.instances.keys().any(|&id| {
            let account = self.account(id);
            account.is_some_and(|a| a.playing_in.as_deref() == Some(group) && a.is_in(group))
        })
    }

    /// Takes the window positions of the group's accounts that are running.
    fn use_current_positions(&mut self, group: String) {
        self.commit_group();
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.save_group_windows(&group).await;
            update(move |app| {
                match app.saved(done) {
                    Some(0) => app.warn(
                        "No window position was taken.",
                        "Launch the group, arrange the windows, then try again.",
                    ),
                    Some(_) => app.groups.layout = Layout::Saved,
                    None => {}
                }
                app.refetch();
            })
        });
    }
}

enum LayoutAct {
    Arrange(Spread),
    UseCurrent,
    Save(Vec<(AccountId, WindowRect)>),
}

pub(super) fn show(app: &mut App, ui: &mut Ui, group: &str) {
    let members = app.members_of(group);
    let mut config = app.groups.data.config_or_default(group);
    let mut act = None;
    let monitors = app.monitors.clone();
    fit_options(ui, &mut config, monitors.len());
    app.save_group(config.clone());
    ui.add_space(10.0);
    if let Some(how) = config.fit {
        fitted(app, ui, group, &monitors, how);
        return;
    }
    app.groups.monitor = app.groups.monitor.min(monitors.len().saturating_sub(1));
    let chosen = app.groups.layout;
    let spread = match chosen {
        Layout::Grid => Some(Spread::Monitor(app.groups.monitor)),
        Layout::Spread => Some(Spread::All),
        Layout::Saved => None,
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(Type::Strong.text("Window layout"));
        for (value, name) in [
            (Layout::Grid, "Grid"),
            (Layout::Spread, "Spread"),
            (Layout::Saved, "Saved positions"),
        ] {
            let on = chosen == value;
            let mut button = Button::new(name).quiet();
            if on {
                button = Button::new(name).icon(Icon::Check);
            }
            let response = ui.add(button);
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
            if response.clicked() {
                app.groups.layout = value;
            }
        }
        if chosen == Layout::Grid && monitors.len() > 1 {
            let current = format!("Monitor {}", app.groups.monitor + 1);
            widgets::select(ui, "Monitor of the grid", &current, None, |ui| {
                for at in 0..monitors.len() {
                    let words = format!("Monitor {}", at + 1);
                    if widgets::menu_item(ui, Item::new(&words)).clicked() {
                        app.groups.monitor = at;
                    }
                }
            });
        }
    });
    // Where each entry's window would be.
    let tiles: Vec<Option<WindowRect>> = match spread {
        Some(spread) => layout::arrange(&monitors, members.len(), spread)
            .into_iter()
            .map(Some)
            .collect(),
        None => members
            .iter()
            .map(|id| {
                let own = config.windows.get(id).copied();
                own.or_else(|| app.account(*id)?.window)
            })
            .collect(),
    };
    ui.horizontal_wrapped(|ui| match spread {
        Some(spread) => {
            let save = Button::new("Save to this group")
                .enabled(!members.is_empty() && !monitors.is_empty());
            if ui.add(save).clicked() {
                let places = members.iter().zip(&tiles);
                let places = places.filter_map(|(id, tile)| Some((*id, (*tile)?)));
                act = Some(LayoutAct::Save(places.collect()));
            }
            let now = Button::new("Arrange now")
                .icon(Icon::Grid)
                .enabled(app.plays_for(group));
            if ui.add(now).clicked() {
                act = Some(LayoutAct::Arrange(spread));
            }
        }
        None => {
            let current = Button::new("Use current positions").enabled(app.running.len() > 0);
            if ui.add(current).clicked() {
                act = Some(LayoutAct::UseCurrent);
            }
        }
    });
    widgets::hint(
        ui,
        match spread {
            Some(_) => "Arrange now moves only the windows of clients launched from this group.",
            None => "Each window opens where it is shown here when the group is launched.",
        },
    );
    if monitors.is_empty() {
        widgets::hint(ui, "The monitors of this PC could not be read.");
    } else {
        preview(app, ui, group, &members, &monitors, &tiles);
    }
    match act {
        Some(LayoutAct::Arrange(spread)) => app.arrange_group(group.to_owned(), spread),
        Some(LayoutAct::UseCurrent) => app.use_current_positions(group.to_owned()),
        Some(LayoutAct::Save(places)) => {
            app.commit_group();
            let mut config = app.groups.data.config_or_default(group);
            config.windows.extend(places);
            app.groups.layout = Layout::Saved;
            app.save_group(config);
        }
        None => {}
    }
}

/// The switch, and what it asks while it is on.
fn fit_options(ui: &mut Ui, config: &mut GroupConfig, monitors: usize) {
    let (fit, arrange) = (&mut config.fit, &mut config.arrange_after_launch);
    section(ui, "Windows", |ui| {
        let title = "Fit to screen";
        let about = "Square windows, left to right and then down. Ignores the window size and \
                     saved positions.";
        setting_row(ui, title, about, |ui, _| {
            let mut on = fit.is_some();
            if switch(ui, &mut on, title).changed() {
                *fit = on.then(FitScreen::default);
            }
        });
        let Some(fit) = fit else {
            let title = "Arrange after launch";
            let about = "Once the launched clients have windows, tiles this group's over all \
                         monitors. Replaces saved positions.";
            setting_row(ui, title, about, |ui, _| {
                switch(ui, arrange, title);
            });
            return;
        };
        setting_row(ui, "Windows per row", "", |ui, _| {
            let words =
                |per_row: Option<u32>| per_row.map_or("Automatic".to_owned(), |n| n.to_string());
            widgets::select(
                ui,
                "Windows per row",
                &words(fit.per_row),
                Some(140.0),
                |ui| {
                    for per_row in std::iter::once(None).chain((1..=6).map(Some)) {
                        if widgets::menu_item(ui, Item::new(&words(per_row))).clicked() {
                            fit.per_row = per_row;
                        }
                    }
                },
            );
        });
        if monitors > 1 {
            setting_row(ui, "Monitor", "", |ui, _| {
                let words = |at: Option<usize>| {
                    at.map_or("All monitors".to_owned(), |at| {
                        format!("Monitor {}", at + 1)
                    })
                };
                let current = words(fit.monitor);
                widgets::select(ui, "Monitor to fit to", &current, Some(140.0), |ui| {
                    for at in std::iter::once(None).chain((0..monitors).map(Some)) {
                        if widgets::menu_item(ui, Item::new(&words(at))).clicked() {
                            fit.monitor = at;
                        }
                    }
                });
            });
        }
    });
}

fn fitted(app: &mut App, ui: &mut Ui, group: &str, monitors: &[WindowRect], how: FitScreen) {
    let mut members = app.members_of(group);
    members.retain(|id| {
        let able = |a: &ram_core::Account| ram_core::schedule::may_switch_to(a.state.kind);
        app.instances.contains_key(id) || app.account(*id).is_some_and(able)
    });
    let again = Button::new("Fit again")
        .icon(Icon::Grid)
        .enabled(app.running.len() > 0);
    if ui.add(again).clicked() {
        app.engine.fit_again();
    }
    widgets::hint(
        ui,
        "Shown with every account that can start. Windows shrink when the rows do not fit on the screen. A \
         window you move stays there until you press Fit again or another client opens or closes.",
    );
    if monitors.is_empty() {
        widgets::hint(ui, "The monitors of this PC could not be read.");
        return;
    }
    let gap = app.settings.system.gap;
    let tiles = layout::fit(monitors, members.len(), how, gap);
    let tiles: Vec<_> = tiles.into_iter().map(Some).collect();
    preview(app, ui, group, &members, monitors, &tiles);
}

fn preview(
    app: &mut App,
    ui: &mut Ui,
    group: &str,
    members: &[AccountId],
    monitors: &[WindowRect],
    tiles: &[Option<WindowRect>],
) {
    let p = widgets::palette(ui);
    let mut edit = None;
    let gap = 12.0;
    let all = ui.available_width().min(620.0);
    let count = monitors.len() as f32;
    let width = ((all - gap * (count - 1.0)) / count).clamp(120.0, 420.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for (at, monitor) in monitors.iter().enumerate() {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let scale = width / monitor.width.max(1) as f32;
                let size = vec2(width, monitor.height as f32 * scale);
                let (screen, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect(
                    screen,
                    theme::RADIUS_CONTROL,
                    p.surface,
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );
                for (&account, tile) in members.iter().zip(tiles) {
                    let Some((home, area, shown)) =
                        tile.and_then(|tile| on_monitor(tile, monitors))
                    else {
                        continue;
                    };
                    if home != at {
                        continue;
                    }
                    let min = screen.min
                        + vec2((shown.x - area.x) as f32, (shown.y - area.y) as f32) * scale;
                    let rect = Rect::from_min_size(
                        min,
                        vec2(shown.width as f32, shown.height as f32) * scale,
                    )
                    .shrink(1.5);
                    let name = app.name_of(account);
                    let id = ui.scope_id().with(("tile", account.0));
                    let response = ui.interact(rect, id, Sense::click());
                    let label = format!("Window of {name}");
                    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                    let fill = if response.hovered() {
                        p.selected
                    } else {
                        p.raised
                    };
                    ui.painter().rect(
                        rect,
                        theme::RADIUS_CHECKBOX,
                        fill,
                        Stroke::new(1.0, p.border),
                        StrokeKind::Inside,
                    );
                    widgets::focus_ring(ui, &response, theme::RADIUS_CHECKBOX);
                    let (cut, _) = widgets::line(
                        ui.painter(),
                        rect.center(),
                        Align2::CENTER_CENTER,
                        rect.width() - 6.0,
                        &name,
                        Type::Secondary,
                        p.text2,
                    );
                    if cut {
                        hover_text(ui, rect, &name);
                    }
                    if response.clicked() {
                        edit = Some(account);
                    }
                }
                let words = format!("Monitor {}, {} x {}", at + 1, monitor.width, monitor.height);
                widgets::hint(ui, &words);
            });
        }
    });
    let hidden = tiles.iter().filter(|t| t.is_none()).count();
    if hidden > 0 {
        ui.horizontal(|ui| {
            icons::paint(
                ui.painter(),
                Icon::Info,
                ui.cursor().min + vec2(7.0, 8.0),
                14.0,
                p.text3,
            );
            ui.add_space(18.0);
            let words = format!("{hidden} without a saved position open where Roblox puts them.");
            widgets::hint(ui, &words);
        });
    }
    if let Some(account) = edit {
        app.open_member(group, account);
    }
}
