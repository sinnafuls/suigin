//! How clients are started.

use std::time::Duration;

use eframe::egui::{self, Ui};
use ram_core::settings::{LONGEST_SUSPEND, LaunchSettings};
use ram_engine::Unlocker;

use super::{flag, number, optional, risky, seconds};
use crate::app::App;
use crate::dialog::Risk;
use crate::theme::Type;
use crate::widgets::{self, Button, Item, section, setting_row};

/// Where an account goes when a game is given without a server.
const SERVERS: [(&str, bool, bool); 3] = [
    ("Any server", false, false),
    ("A random one with room", true, false),
    ("The one with fewest players", true, true),
];

const THROUGH: [(&str, bool); 2] = [("Roblox client", false), ("Registered handler", true)];

fn server_choice(launch: &LaunchSettings) -> &'static str {
    match (launch.shuffle_server, launch.shuffle_prefers_smallest) {
        (false, _) => SERVERS[0].0,
        (true, false) => SERVERS[1].0,
        (true, true) => SERVERS[2].0,
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let launch = &mut app.editing.launch;
    section(ui, "Queue", |ui| {
        setting_row(ui, "Wait between launches", "", |ui, label| {
            seconds(ui, label, &mut launch.delay, 1..=600);
        });
        let about = "When Roblox asks to slow down.";
        setting_row(ui, "Longest wait", about, |ui, label| {
            seconds(ui, label, &mut launch.max_delay, 1..=3600);
        });
        flag(
            ui,
            "Close the account's previous client",
            "",
            &mut launch.close_previous_instance,
        );
        let mut minutes = launch.min_launch_gap.map(|gap| gap.as_secs() / 60);
        let words = (
            "Time between launches of one account",
            "An earlier launch waits.",
        );
        optional(ui, words, &mut minutes, 10, 1..=1440, " minutes");
        launch.min_launch_gap = minutes.map(|m| Duration::from_secs(m * 60));
        let mut held = launch.suspend_after_launch.map(|time| time.as_secs());
        let words = (
            "Suspend a client after launch",
            "Freezes it from outside, then resumes it.",
        );
        let longest = LONGEST_SUSPEND.as_secs();
        optional(ui, words, &mut held, 5, 1..=longest, " seconds");
        launch.suspend_after_launch = held.map(Duration::from_secs);
        flag(
            ui,
            "Check for experience bans (beta)",
            "Asks Roblox before a launch, at most every ten minutes an account.",
            &mut launch.check_experience_ban,
        );
    });
    let mut choose = false;
    section(ui, "Client", |ui| {
        let title = "Frame rate cap";
        optional(ui, (title, ""), &mut launch.fps_cap, 60, 1..=1000, " fps");
        let file = launch.custom_client_settings.as_ref();
        let about = file.map_or_else(
            || "No file chosen.".to_owned(),
            |path| path.display().to_string(),
        );
        setting_row(ui, "Custom client settings", &about, |ui, _| {
            choose = ui.add(Button::new("Choose file\u{2026}")).clicked();
            let remove = Button::new("Remove").name("Remove the client settings file");
            if launch.custom_client_settings.is_some() && ui.add(remove).clicked() {
                launch.custom_client_settings = None;
            }
        });
        let title = "Server when none is set";
        setting_row(ui, title, "", |ui, _| {
            let current = server_choice(launch);
            widgets::select(ui, title, current, None, |ui| {
                for (name, shuffle, smallest) in SERVERS {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        launch.shuffle_server = shuffle;
                        launch.shuffle_prefers_smallest = smallest;
                        ui.close();
                    }
                }
            });
        });
        if launch.shuffle_server && !launch.shuffle_prefers_smallest {
            let about = "More pages give more servers to pick from, and take longer.";
            setting_row(ui, "Pages of servers to read", about, |ui, label| {
                number(ui, label, &mut launch.shuffle_pages, 1..=50, "");
            });
        }
        let title = "Start through";
        let about = "The registered handler may be a bootstrapper you installed.";
        setting_row(ui, title, about, |ui, _| {
            let current = THROUGH[usize::from(launch.use_protocol_handler)].0;
            widgets::select(ui, title, current, None, |ui| {
                for (name, handler) in THROUGH {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        launch.use_protocol_handler = handler;
                        ui.close();
                    }
                }
            });
        });
    });
    if launch.use_protocol_handler {
        ui.add(egui::Label::new(Type::Secondary.text(
            "Through a handler the app cannot tell which process it started until the client \
             writes its log.",
        )));
    }
    if choose {
        app.choose_client_settings();
    }
    unlocker(app, ui);
}

fn unlocker(app: &mut App, ui: &mut Ui) {
    let on = app.editing.unlocker.on();
    let state = app.engine.unlocker();
    let mut choose = false;
    section(ui, "FPS unlocker of another maker", |ui| {
        let about = match (on, state) {
            (false, _) => "Off. The frame rate cap above needs no other program.",
            (true, None) => "On. Looked for every 30 seconds while clients run.",
            (true, Some(Unlocker::Running)) => "Running.",
            (true, Some(Unlocker::Stopped)) => {
                "Not running. Started again once all clients were closed."
            }
            (true, Some(Unlocker::Missing)) => "The program is not there.",
            (true, Some(Unlocker::Failed)) => "Windows did not start it.",
        };
        let title = "Start it while clients run";
        risky(app, ui, Risk::Unlocker, on, title, about);
        let settings = &mut app.editing.unlocker;
        let folder = settings.folder.as_ref().map_or_else(
            || "No folder chosen.".to_owned(),
            |path| path.display().to_string(),
        );
        setting_row(ui, "Its folder", &folder, |ui, _| {
            let button = Button::new("Choose\u{2026}").name("Choose the unlocker folder");
            choose = ui.add(button).clicked();
        });
        setting_row(
            ui,
            "Program name",
            "An .exe in that folder.",
            |ui, label| {
                ui.set_min_width(160.0);
                let edit = egui::TextEdit::singleline(&mut settings.program)
                    .hint_text("unlocker.exe")
                    .char_limit(128)
                    .desired_width(160.0)
                    .min_size(egui::vec2(160.0, 0.0));
                widgets::field(ui, edit).labelled_by(label);
            },
        );
    });
    if choose {
        app.choose_unlocker_folder();
    }
}
