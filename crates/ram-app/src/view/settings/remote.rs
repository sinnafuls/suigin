//! The remote command channel and the Windows service. Both are off until the
//! user sets them up here.

use std::sync::Arc;

use eframe::egui::{self, Ui, WidgetInfo, accesskit::Role};
use ram_core::settings::{RemoteScope, RemoteTransport};
use ram_service::ServiceState;

use super::local_api::cookie_log;
use super::{risky, wide_field};
use crate::app::App;
use crate::background::update as apply;
use crate::dialog::{Risk, SecretInput};
use crate::services::CookieRead;
use crate::view::forget;
use crate::widgets::{self, Button, section, setting_row, switch};

/// What the page remembers.
#[derive(Default)]
pub(crate) struct State {
    /// The token being typed.
    token: SecretInput,
    pub has_token: bool,
    /// `None` while the log is read.
    pub cookie_reads: Option<Vec<CookieRead>>,
    /// How the connection is doing.
    pub status: Option<String>,
    /// `None` until Windows was asked.
    pub service: Option<ServiceState>,
}

impl State {
    pub fn leave(&mut self) {
        self.token.clear();
        self.service = None;
        self.cookie_reads = None;
    }
}

const TRANSPORTS: [(RemoteTransport, &str, &str); 3] = [
    (
        RemoteTransport::LongPoll,
        "HTTP long-poll",
        "Asks the server for the next command.",
    ),
    (
        RemoteTransport::WebSocket,
        "WebSocket",
        "Keeps one connection to /ws/realtime.",
    ),
    (
        RemoteTransport::SocketIo,
        "Socket.IO",
        "For a Socket.IO server.",
    ),
];

const SCOPES: [(RemoteScope, &str, &str); 4] = [
    (
        RemoteScope::Manage,
        "Manage accounts and clients",
        "Add, remove, check and switch accounts; close all clients.",
    ),
    (
        RemoteScope::Settings,
        "Change a few settings",
        "Launch delay, shuffling, hidden names and notifications.",
    ),
    (
        RemoteScope::Scripts,
        "Write scripts",
        "Into your approved script hosts. They run signed in as your accounts.",
    ),
    (
        RemoteScope::ReadCookies,
        "Read cookies (full sign-ins)",
        "Only of accounts the server names.",
    ),
];

impl App {
    pub(crate) fn load_service_state(&mut self) {
        if self.services.app_folder.is_none() {
            return;
        }
        self.background.read(async {
            let state = tokio::task::spawn_blocking(ram_service::service_state).await;
            let state = state.unwrap_or(ServiceState::Unknown);
            apply(move |app| app.services.page.remote.service = Some(state))
        });
    }

    fn run_service(&mut self, command: &str) {
        let Some(folder) = &self.services.app_folder else {
            return;
        };
        if let Err(why) = crate::services::remote::run_elevated(folder, command) {
            self.warn(why, "Answer yes to the Windows prompt to go on.");
        }
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    widgets::hint(
        ui,
        "Optional. Lets your own server send commands to this app. A leaked token gives \
         whoever has it access to your accounts.",
    );
    let on = app.editing.remote.on();
    section(ui, "Server", |ui| {
        let checked = ram_companion::check_endpoint(&app.editing.remote.endpoint);
        let about = match (on, &checked) {
            (true, _) => "On.",
            (false, Ok(_)) => "Off.",
            (false, Err(why)) => why,
        };
        let title = "Accept remote commands";
        ui.add_enabled_ui(on || checked.is_ok(), |ui| {
            risky(app, ui, Risk::Remote, on, title, about);
        });
        let about = "https:// or wss://. Changing it turns the channel off.";
        setting_row(ui, "Server address", about, |ui, label| {
            wide_field(ui, label, &mut app.editing.remote.endpoint);
        });
        for (value, name, about) in TRANSPORTS {
            setting_row(ui, name, about, |ui, _| {
                let kind = &mut app.editing.remote.transport;
                widgets::radio(ui, kind, value, "").widget_info(|| {
                    WidgetInfo::selected(Role::RadioButton, true, *kind == value, name)
                });
            });
        }
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            token(app, ui);
        });
    });
    if on && let Some(status) = app.services.page.remote.status.clone() {
        ui.add_space(8.0);
        widgets::hint(ui, &status);
        if ui.add(Button::new("Reconnect")).clicked()
            && let Some(channel) = &mut app.services.remote
        {
            channel.renew();
            channel.set(&app.settings.remote);
        }
    }
    section(ui, "What the server may do", |ui| {
        for (scope, name, about) in SCOPES {
            let has = app.editing.remote.scopes.contains(&scope);
            setting_row(ui, name, about, |ui, _| {
                ui.add_enabled_ui(on, |ui| {
                    let mut wanted = has;
                    if !switch(ui, &mut wanted, name).changed() {
                        return;
                    }
                    match scope {
                        RemoteScope::ReadCookies => {
                            app.toggle_risky(Risk::RemoteCookies, wanted);
                        }
                        RemoteScope::Scripts => app.toggle_risky(Risk::RemoteScripts, wanted),
                        _ if wanted => app.editing.remote.scopes.push(scope),
                        _ => app.editing.remote.scopes.retain(|s| *s != scope),
                    }
                });
            });
        }
    });
    section(ui, "Power", |ui| {
        let allowed = app.editing.remote.allow_power;
        let about = "With 60 seconds of notice.";
        ui.add_enabled_ui(on || allowed, |ui| {
            let title = "Let the server restart or shut down this PC";
            risky(app, ui, Risk::RemotePower, allowed, title, about);
        });
    });
    let reads = app.services.page.remote.cookie_reads.as_deref();
    cookie_log(app, ui, "Cookies read by the server", reads);
    service(app, ui);
}

fn token(app: &mut App, ui: &mut Ui) {
    let saved = app.services.page.remote.has_token;
    widgets::hint(
        ui,
        if saved {
            "A token is saved."
        } else {
            "No token saved for this address."
        },
    );
    let typed = &mut app.services.page.remote.token;
    let id = ui.make_persistent_id("remote-token");
    let edit = egui::TextEdit::singleline(&mut typed.0)
        .id(id)
        .password(true)
        .desired_width(ui.available_width() - 18.0);
    let field = widgets::labelled(ui, "New token", edit);
    if typed.0.is_empty() && !field.has_focus() {
        // Undo would bring a cleared token back.
        forget(ui.ctx(), id);
    }
    let usable = typed.0.len() >= 16 && !app.editing.remote.endpoint.is_empty();
    let (save, remove) = ui
        .horizontal(|ui| {
            let button = Button::new("Save").name("Save the remote token");
            let save = ui.add(button.enabled(usable)).clicked();
            let button = Button::new("Remove").name("Remove the remote token");
            (save, ui.add(button.enabled(saved)).clicked())
        })
        .inner;
    let new = if save {
        Some(typed.take())
    } else if remove {
        None
    } else {
        return;
    };
    let engine = Arc::clone(&app.engine);
    let endpoint = app.editing.remote.endpoint.clone();
    app.change(async move { engine.set_remote_token(new, &endpoint).await });
    if let Some(channel) = &mut app.services.remote {
        channel.renew();
    }
}

fn service(app: &mut App, ui: &mut Ui) {
    let available = app.services.app_folder.is_some();
    let state = app.services.page.remote.service;
    let mut command = None;
    let mut refresh = false;
    section(ui, "Windows service", |ui| {
        let about = match state {
            Some(state) => format!("The service is {}.", state.words()),
            None => "Lets an administrator start and stop this app.".to_owned(),
        };
        let installed = matches!(state, Some(ServiceState::Running | ServiceState::Stopped));
        setting_row(ui, "SuiginService", &about, |ui, _| {
            let (words, what) = if installed {
                ("Uninstall", "uninstall")
            } else {
                ("Install", "install")
            };
            let name = format!("{words} the service");
            let button = Button::new(words).name(&name).enabled(available);
            if ui.add(button).clicked() {
                command = Some(what);
            }
            let button = Button::new("Refresh").name("Ask for the service's state again");
            refresh = ui.add(button.enabled(available)).clicked();
        });
        let about = "Danger: Windows stops asking before programs take full control.";
        setting_row(ui, "UAC never notify", about, |ui, _| {
            let button = Button::new("Turn on").name("Set UAC to never notify");
            if ui.add(button.enabled(installed)).clicked() {
                command = Some("uac-never-notify");
            }
            let button = Button::new("Restore").name("Restore the UAC settings");
            if ui.add(button.enabled(installed)).clicked() {
                command = Some("uac-restore");
            }
        });
    });
    widgets::hint(
        ui,
        "Each of these asks for administrator rights, opens a window that says what it will \
         do, and waits for you to type yes. The app itself does not need the service.",
    );
    if let Some(command) = command {
        app.run_service(command);
    }
    if refresh || command.is_some() {
        app.load_service_state();
    }
}
