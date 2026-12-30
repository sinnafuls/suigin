//! The Scripts settings: the script hosts the user approved, the scripts kept
//! in their folders and what those report.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Ui};
use ram_core::scripts::{HostKind, RemoteLoader, ScriptHost, ScriptStatus, StatsRead};

use super::{flag, risky};
use crate::app::App;
use crate::background::update;
use crate::dialog::{Dialog, Risk};
use crate::view::schedules::ScheduleDialog;
use crate::widgets::{self, Button, section, setting_row};

type Found = (HostKind, PathBuf, Result<ScriptHost, &'static str>);

#[derive(Default)]
pub(crate) struct ScriptsPage {
    pub status: ScriptStatus,
    /// Installed hosts, once looked for.
    found: Option<Vec<Found>>,
    /// The folder and program typed for another host.
    folder: String,
    program: String,
    checked: Option<ScriptHost>,
}

fn folders(host: &ScriptHost) -> String {
    let list = |paths: &[PathBuf]| {
        let paths = paths.iter().map(|p| p.display().to_string());
        paths.collect::<Vec<_>>().join(", ")
    };
    let reads = host.workspace.as_ref().map_or_else(
        || "No workspace folder, so nothing is read.".to_owned(),
        |folder| format!("Reads from {}.", folder.display()),
    );
    let program = host.exe.as_ref().map_or_else(
        || "No program to start.".to_owned(),
        |exe| format!("Program: {}.", exe.display()),
    );
    format!("Writes into {}. {reads} {program}", list(&host.autoexec))
}

impl App {
    pub(crate) fn load_scripts(&mut self) {
        self.scripts.status = self.engine.script_status();
    }

    pub(crate) fn find_hosts(&mut self) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.find_hosts().await;
            update(move |app| match found {
                Ok(found) => app.scripts.found = Some(found),
                Err(error) => app.report(&error),
            })
        });
    }

    fn check_host(&mut self) {
        let typed = |text: &str| {
            let text = text.trim().trim_matches('"');
            (!text.is_empty()).then(|| PathBuf::from(text))
        };
        let Some(folder) = typed(&self.scripts.folder) else {
            return;
        };
        let program = typed(&self.scripts.program);
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let checked = engine.check_host(folder, program).await;
            update(move |app| match checked {
                Ok(host) => app.scripts.checked = Some(host),
                Err(error) => app.report(&error),
            })
        });
    }

    fn start_host(&mut self, root: PathBuf) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let started = engine.start_host(&root).await;
            update(move |app| match started {
                Ok(()) => app.info("The script host is running."),
                Err(error) => app.report(&error),
            })
        });
    }

    pub(crate) fn restart_host(&mut self, root: PathBuf) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let done = engine.restart_host(&root).await;
            update(move |app| match done {
                Ok(()) => app.info("The script host was restarted."),
                Err(error) => app.report(&error),
            })
        });
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    widgets::hint(
        ui,
        "For a script host you already use. Running one is against Roblox\u{2019}s rules and \
         can cost the account. Suigin writes only files named suigin-*.lua, only into the \
         folders you approve.",
    );
    hosts(app, ui);
    other_folder(app, ui);
    let scripts = &mut app.editing.scripts;
    section(ui, "Scripts", |ui| {
        flag(
            ui,
            "Heartbeat",
            "Writes a small file every few seconds. A stale one is shown and closes nothing.",
            &mut scripts.heartbeat,
        );
        flag(
            ui,
            "Stats writer",
            "Writes the numbers that goals on the Schedules page are checked against.",
            &mut scripts.stats,
        );
    });
    remote(app, ui);
    per_account(app, ui);
    results(app, ui);
}

/// Scripts of the library, each written into the approved folders for the
/// accounts it is given to. Off until its own notice is accepted.
fn per_account(app: &mut App, ui: &mut Ui) {
    let on = app.editing.scripts.per_account_on();
    let saved = app.settings.scripts.per_account_on();
    section(ui, "Scripts for each account", |ui| {
        risky(
            app,
            ui,
            Risk::AccountScripts,
            on,
            "Run scripts in your accounts' clients",
            if saved {
                "On. Scripts on the Scripts page are written into the approved folders."
            } else {
                "Off. The Scripts page keeps your scripts, and no client runs them."
            },
        );
        let hosted = !app.settings.scripts.hosts.is_empty();
        setting_row(
            ui,
            "Scripts page",
            if hosted {
                "Write a script, then choose the accounts whose client runs it."
            } else {
                "Approve a host folder above first. The Scripts page in the sidebar then appears."
            },
            |ui, _| {
                let button = Button::new("Open Scripts").enabled(hosted);
                if ui.add(button).clicked() {
                    app.open_page(crate::app::Page::Scripts);
                }
            },
        );
    });
}

fn hosts(app: &mut App, ui: &mut Ui) {
    let approved = app.settings.scripts.hosts.clone();
    let mut find = false;
    let mut approve = None;
    let mut remove = None;
    let mut start = None;
    let mut restart = None;
    section(ui, "Script hosts", |ui| {
        for host in &approved {
            let title = format!("{}, approved", host.kind.name());
            ui.push_id(&host.root, |ui| {
                setting_row(ui, &title, &folders(host), |ui, _| {
                    let name = format!("Remove {}", host.kind.name());
                    if ui.add(Button::new("Remove").name(&name)).clicked() {
                        remove = Some(host.root.clone());
                    }
                    if host.exe.is_some() {
                        if ui.add(Button::new("Restart\u{2026}")).clicked() {
                            restart = Some(host.root.clone());
                        }
                        if ui.add(Button::new("Start")).clicked() {
                            start = Some(host.root.clone());
                        }
                    }
                });
            });
        }
        for (kind, root, host) in app.scripts.found.iter().flatten() {
            if approved.iter().any(|h| h.root == *root) {
                continue;
            }
            let about = match host {
                Ok(host) => folders(host),
                Err(why) => format!("{}. {why}", root.display()),
            };
            ui.push_id(root, |ui| {
                setting_row(ui, kind.name(), &about, |ui, _| {
                    let name = format!("Approve {}", kind.name());
                    if let Ok(host) = host
                        && ui.add(Button::new("Approve").name(&name)).clicked()
                    {
                        approve = Some(host.clone());
                    }
                });
            });
        }
        let about = match &app.scripts.found {
            Some(found) if found.is_empty() => "None of the usual folders is there.",
            _ => "Volt, Seliware, Wave and Potassium in your local app data.",
        };
        setting_row(ui, "Installed hosts", about, |ui, _| {
            find = ui.add(Button::new("Look for hosts")).clicked();
        });
    });
    let potassium = |kind: HostKind| kind == HostKind::Potassium;
    if approved.iter().any(|h| potassium(h.kind))
        || app.scripts.found.iter().flatten().any(|f| potassium(f.0))
    {
        widgets::hint(
            ui,
            "Potassium is said to work best from a folder directly on C:\\. This is advice that \
             Suigin has not tested; it does not require it.",
        );
    }
    if find {
        app.find_hosts();
    }
    if let Some(host) = approve {
        let engine = Arc::clone(&app.engine);
        app.change(async move { engine.approve_host(host).await });
    }
    if let Some(root) = remove {
        let engine = Arc::clone(&app.engine);
        app.change(async move { engine.remove_host(&root).await });
    }
    if let Some(root) = start {
        app.start_host(root);
    }
    if let Some(root) = restart {
        app.dialog = Some(Dialog::Schedule(ScheduleDialog::RestartHost(root)));
    }
}

fn other_folder(app: &mut App, ui: &mut Ui) {
    let mut check = false;
    let mut approve = false;
    let page = &mut app.scripts;
    section(ui, "Another folder", |ui| {
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for (name, text) in [
                ("Host folder", &mut page.folder),
                ("Program to start (optional)", &mut page.program),
            ] {
                let edit =
                    egui::TextEdit::singleline(text).desired_width(ui.available_width() - 18.0);
                widgets::labelled(ui, name, edit);
            }
            let typed = !page.folder.trim().is_empty();
            check = ui
                .add(Button::new("Look in this folder").enabled(typed))
                .clicked();
        });
        if let Some(host) = &page.checked {
            setting_row(ui, "Found", &folders(host), |ui, _| {
                approve = ui
                    .add(Button::new("Approve").name("Approve the folder"))
                    .clicked();
            });
        }
    });
    if check {
        app.check_host();
    }
    if approve && let Some(host) = app.scripts.checked.take() {
        let engine = Arc::clone(&app.engine);
        app.change(async move { engine.approve_host(host).await });
    }
}

fn loader(app: &mut App, ui: &mut Ui, risk: Risk, title: &str, name: &str) {
    let pick = |app: &App| -> RemoteLoader {
        match risk {
            Risk::Tracker => app.editing.scripts.tracker.clone(),
            _ => app.editing.scripts.game_change.clone(),
        }
    };
    let mut url = pick(app).url;
    egui::Frame::new().inner_margin(12).show(ui, |ui| {
        let edit = egui::TextEdit::singleline(&mut url)
            .hint_text("https://\u{2026}")
            .desired_width(ui.available_width() - 18.0);
        widgets::labelled(ui, name, edit);
    });
    let scripts = &mut app.editing.scripts;
    match risk {
        Risk::Tracker => scripts.tracker.url = url,
        _ => scripts.game_change.url = url,
    }
    let loader = pick(app);
    let on = loader.active().is_some();
    let about = if on {
        format!("Runs the code at {} in every client.", loader.url)
    } else if loader.url.is_empty() {
        "No address, no file.".to_owned()
    } else {
        "Off.".to_owned()
    };
    if on || !loader.url.is_empty() {
        risky(app, ui, risk, on, title, &about);
    } else {
        setting_row(ui, title, &about, |_, _| {});
    }
}

fn remote(app: &mut App, ui: &mut Ui) {
    section(ui, "Code from the internet", |ui| {
        loader(app, ui, Risk::Tracker, "Tracker", "Tracker address");
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            let edit = egui::TextEdit::singleline(&mut app.editing.scripts.tracker_id)
                .desired_width(ui.available_width() - 18.0);
            widgets::labelled(ui, "Tracker identity (optional, not a secret)", edit);
        });
        loader(
            app,
            ui,
            Risk::GameChange,
            "Game change",
            "Game change address",
        );
    });
}

fn results(app: &mut App, ui: &mut Ui) {
    let status = &app.scripts.status;
    if !status.files.is_empty() {
        section(ui, "Scripts in place", |ui| {
            for file in &status.files {
                let about = file.problem.as_deref().unwrap_or("In place.");
                let title = file.path.display().to_string();
                setting_row(ui, &title, about, |_, _| {});
            }
        });
    }
    section(ui, "Last results", |ui| {
        if status.accounts.is_empty() {
            setting_row(ui, "No running account", "", |_, _| {});
        }
        let mut accounts: Vec<_> = status.accounts.iter().collect();
        accounts.sort_by_key(|(id, _)| app.name_of(**id));
        for (&id, says) in accounts {
            let stats = match &says.stats {
                StatsRead::NotSeen => "not seen",
                StatsRead::Waiting => "waiting",
                StatsRead::Fresh => "fresh",
                StatsRead::Stale => "stale",
                StatsRead::Unreadable(why) => why,
            };
            let mut about = format!("Heartbeat: {}. Stats: {stats}.", says.heartbeat.words());
            if let Some(goal) = &says.goal {
                about = format!("{about} {goal}.");
            }
            setting_row(ui, &app.name_of(id), &about, |_, _| {});
        }
    });
}
