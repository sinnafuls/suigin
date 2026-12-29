//! The bar under the account list that starts clients.

use eframe::egui::{self, Key, Ui, vec2};

use crate::app::{App, Zone};
use crate::dialog::Dialog;
use crate::icons::Icon;
use crate::launch::{LaunchForm, Mode, game_target, private_server};
use crate::theme;
use crate::view::GameDialog;
use crate::widgets::{self, Button, Item};

/// A field with an accessible name instead of a visible one. True on Enter.
/// A `secret` one shows its text only while it has the keyboard.
fn entry(
    ui: &mut Ui,
    text: &mut String,
    name: &str,
    hint: &str,
    width: f32,
    secret: bool,
    focus: bool,
) -> bool {
    let id = egui::Id::unique(("launch bar", name));
    let masked = secret && !ui.memory(|m| m.has_focus(id));
    let response = widgets::field(
        ui,
        egui::TextEdit::singleline(text)
            .id(id)
            .password(masked)
            .hint_text(hint)
            .desired_width((width - 20.0).max(20.0)),
    );
    if focus {
        response.request_focus();
    }
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, name));
    response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    let bar = ui.max_rect();
    ui.painter()
        .hline(bar.x_range(), bar.top() + 0.5, (1.0, p.border));
    let inner = bar.shrink2(vec2(16.0, (theme::LAUNCH_BAR - theme::CONTROL) / 2.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            contents(app, ui);
        },
    );
}

fn contents(app: &mut App, ui: &mut Ui) {
    let mut launch = false;
    let mode = app.launch.mode.name();
    let select = widgets::select(ui, "Launch to", mode, None, |ui| {
        for mode in Mode::ALL {
            if widgets::menu_item(ui, Item::new(mode.name())).clicked() {
                app.launch.mode = mode;
            }
        }
    });
    if app.zone == Zone::LaunchBar && std::mem::take(&mut app.focus_zone) {
        select.request_focus();
    }

    let count = app.selection.len();
    let text = if count > 1 {
        format!("Launch {count}")
    } else {
        "Launch".to_owned()
    };
    let pending = count > 0 && app.selected().iter().all(|id| app.stages.contains_key(id));
    let button = Button::new(&text)
        .primary()
        .icon(Icon::Play)
        .enabled(count > 0)
        .busy(pending);
    let space = ui.spacing().item_spacing.x;
    let taken = button.size(ui).x + theme::CONTROL + 2.0 * space;
    let room = (ui.available_width() - taken).max(80.0);
    let focus = std::mem::take(&mut app.access.focus_target);
    match app.launch.mode {
        Mode::Game => {
            let first = (room - space) * 1.3 / 2.3;
            launch |= entry(
                ui,
                &mut app.launch.game,
                "Game or place ID",
                "Game link or place ID",
                first,
                false,
                focus,
            );
            let private = private_server(&app.launch.server);
            launch |= entry(
                ui,
                &mut app.launch.server,
                "Server",
                "Any server, ID or private link",
                room - space - first,
                private,
                false,
            );
        }
        Mode::Follow => {
            launch |= entry(
                ui,
                &mut app.launch.user,
                "User to follow",
                "User ID or profile link",
                room,
                false,
                focus,
            );
        }
    }

    let star = ui.add(Button::only(Icon::Star, "Favourite and recent games"));
    egui::Popup::menu(&star).show(|ui| {
        ui.set_width(240.0);
        let mut picked = None;
        if app.favourites.is_empty() && app.recent.is_empty() {
            widgets::hint(ui, "No favourite or recent games yet.");
        }
        for game in &app.favourites {
            if widgets::menu_item(ui, Item::new(&game.name).icon(Icon::Star)).clicked() {
                picked = Some(game.target.clone());
            }
        }
        for game in &app.recent {
            let place = game.place.to_string();
            let name = if game.name.is_empty() {
                &place
            } else {
                &game.name
            };
            if widgets::menu_item(ui, Item::new(name).icon(Icon::Clock)).clicked() {
                picked = Some(ram_core::account::JoinTarget::Place { place: game.place });
            }
        }
        if let Some(target) = picked {
            app.pick_game(&target);
        }
        save_typed(app, ui);
    });

    launch |= ui.add(button).clicked();
    if launch {
        app.launch_selected();
    }
}

/// Offers to name what is typed, unless it is saved already.
fn save_typed(app: &mut App, ui: &mut Ui) {
    let LaunchForm { game, server, .. } = &app.launch;
    let typed = (app.launch.mode == Mode::Game)
        .then(|| game_target(game, server).ok().flatten())
        .flatten();
    if typed.is_none_or(|t| app.favourites.iter().any(|f| f.target == t)) {
        return;
    }
    ui.separator();
    let save = Item::new("Save as favourite\u{2026}").icon(Icon::Plus);
    if widgets::menu_item(ui, save).clicked() {
        app.dialog = Some(Dialog::Game(GameDialog::AddFavourite {
            name: String::new(),
            game: app.launch.game.clone(),
            server: app.launch.server.clone(),
            error: None,
        }));
    }
}
