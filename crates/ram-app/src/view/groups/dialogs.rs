//! The Server pools tab and the dialogs of the Groups page.

use eframe::egui::{self, Ui};
use ram_core::account::JoinTarget;
use ram_core::groups::{MAX_NAME_CHARS, PoolServer, ServerPool};
use uuid::Uuid;

use super::super::forget;
use super::super::schedules::group_label;
use crate::app::App;
use crate::dialog::{Dialog, SecretInput};
use crate::icons::Icon;
use crate::launch::{fields_of, game_target};
use crate::widgets::{self, Button, Tone, section, setting_row};

pub(crate) enum GroupDialog {
    /// A new group, or a new name for one.
    Name {
        old: Option<String>,
        name: String,
    },
    Delete(String),
    /// A new pool, or a new name for one.
    Pool {
        id: Option<Uuid>,
        name: String,
    },
    Server(ServerForm),
    DeletePool(Uuid),
    DeleteServer {
        pool: Uuid,
        server: Uuid,
    },
}

pub(crate) struct ServerForm {
    pub pool: Uuid,
    /// `None` for a new server.
    pub id: Option<Uuid>,
    pub name: String,
    pub place: String,
    /// A secret: shown masked and wiped with the dialog.
    pub link: SecretInput,
    pub reveal: bool,
    pub error: Option<&'static str>,
}

impl ServerForm {
    pub fn new(pool: Uuid, server: Option<&PoolServer>) -> Self {
        let (place, link) = server.map_or_else(Default::default, |s| fields_of(&s.target));
        Self {
            pool,
            id: server.map(|s| s.id),
            name: server.map_or_else(String::new, |s| s.name.clone()),
            place,
            link: SecretInput(link),
            reveal: false,
            error: None,
        }
    }

    /// The server the fields describe. Never quotes the link.
    fn server(&self) -> Result<PoolServer, &'static str> {
        if self.name.trim().is_empty() {
            return Err("Enter a name.");
        }
        match game_target(&self.place, &self.link.0)? {
            Some(target @ (JoinTarget::Place { .. } | JoinTarget::PrivateServer { .. })) => {
                Ok(PoolServer {
                    id: self.id.unwrap_or_else(Uuid::new_v4),
                    name: self.name.trim().to_owned(),
                    target,
                })
            }
            Some(_) => Err("The link must be a private server link."),
            None => Err("Enter a place or a private server link."),
        }
    }
}

pub(super) fn pools(app: &mut App, ui: &mut Ui) {
    ui.add_space(8.0);
    let mut ask = None;
    if ui.add(Button::new("New pool").icon(Icon::Plus)).clicked() {
        ask = Some(GroupDialog::Pool {
            id: None,
            name: String::new(),
        });
    }
    if app.groups.data.pools.is_empty() {
        widgets::hint(
            ui,
            "A pool is a named list of places and private servers that groups \
             share out between their accounts.",
        );
    }
    for pool in &app.groups.data.pools {
        section(ui, &pool.name, |ui| {
            for server in &pool.servers {
                let about = match &server.target {
                    JoinTarget::PrivateServer { place, .. } => {
                        format!("Private server, place {place}")
                    }
                    JoinTarget::Place { place } => format!("Public, place {place}"),
                    _ => String::new(),
                };
                setting_row(ui, &server.name, &about, |ui, _| {
                    let name = format!("Edit {} in {}", server.name, pool.name);
                    if ui.add(Button::new("Edit").name(&name)).clicked() {
                        ask = Some(GroupDialog::Server(ServerForm::new(pool.id, Some(server))));
                    }
                    let name = format!("Delete {} from {}", server.name, pool.name);
                    if ui.add(Button::new("Delete").name(&name).danger()).clicked() {
                        ask = Some(GroupDialog::DeleteServer {
                            pool: pool.id,
                            server: server.id,
                        });
                    }
                });
            }
            let count = format!("Servers: {}", pool.servers.len());
            setting_row(ui, &count, "", |ui, _| {
                let name = format!("Add server to {}", pool.name);
                if ui.add(Button::new("Add server").name(&name)).clicked() {
                    ask = Some(GroupDialog::Server(ServerForm::new(pool.id, None)));
                }
                let name = format!("Rename {}", pool.name);
                if ui.add(Button::new("Rename").name(&name)).clicked() {
                    ask = Some(GroupDialog::Pool {
                        id: Some(pool.id),
                        name: pool.name.clone(),
                    });
                }
                let name = format!("Delete pool {}", pool.name);
                let delete = Button::new("Delete pool").name(&name).danger();
                if ui.add(delete).clicked() {
                    ask = Some(GroupDialog::DeletePool(pool.id));
                }
            });
        });
    }
    if let Some(ask) = ask {
        app.dialog = Some(Dialog::Groups(ask));
    }
}

type Run = Box<dyn FnOnce(&mut App)>;

fn close(app: &mut App) {
    app.dialog = None;
}

/// Cancel and `yes`. Returns what was pressed.
fn answers(ui: &mut Ui, yes: Button<'_>) -> (bool, bool) {
    let answers = widgets::footer(ui, &[], &[Button::new("Cancel"), yes]);
    (answers[0].clicked(), answers[1].clicked())
}

pub(in crate::view) fn dialog(app: &App, ui: &mut Ui, dialog: &mut GroupDialog) -> Option<Run> {
    let data = &app.groups.data;
    let (cancel, run): (bool, Option<Run>) = match dialog {
        GroupDialog::Name { old, name } => {
            let title = if old.is_some() {
                "Rename the group"
            } else {
                "New group"
            };
            widgets::dialog_title(ui, title);
            let edit = egui::TextEdit::singleline(name)
                .id_salt("group name")
                .char_limit(MAX_NAME_CHARS)
                .desired_width(f32::INFINITY);
            widgets::labelled(ui, "Group name", edit);
            widgets::hint(
                ui,
                "Start with a number, such as \u{201c}1 Main\u{201d}, to set the order.",
            );
            let ready = !name.trim().is_empty();
            let (cancel, yes) = answers(ui, Button::new("Save").primary().enabled(ready));
            let run = yes.then(|| {
                let (old, name) = (old.clone(), name.clone());
                Box::new(move |app: &mut App| {
                    close(app);
                    app.name_group(old, name);
                }) as Run
            });
            (cancel, run)
        }
        GroupDialog::Delete(group) => {
            widgets::dialog_title(ui, &format!("Delete {}?", group_label(group)));
            widgets::text(
                ui,
                "Its settings, games, window positions and hotkey are deleted. The accounts \
                 are kept.",
            );
            let (cancel, yes) = answers(ui, Button::new("Delete").danger());
            let run = yes.then(|| {
                let group = group.clone();
                Box::new(move |app: &mut App| {
                    close(app);
                    app.delete_group(group);
                }) as Run
            });
            (cancel, run)
        }
        GroupDialog::Pool { id, name } => {
            let title = if id.is_some() {
                "Rename the pool"
            } else {
                "New server pool"
            };
            widgets::dialog_title(ui, title);
            let edit = egui::TextEdit::singleline(name).desired_width(f32::INFINITY);
            widgets::labelled(ui, "Pool name", edit);
            let ready = !name.trim().is_empty();
            let (cancel, yes) = answers(ui, Button::new("Save").primary().enabled(ready));
            let mut pool = data.pool(*id).cloned().unwrap_or_else(|| ServerPool {
                id: Uuid::new_v4(),
                name: String::new(),
                servers: Vec::new(),
            });
            name.trim().clone_into(&mut pool.name);
            let run = yes.then(|| {
                Box::new(move |app: &mut App| {
                    close(app);
                    app.save_pool(pool);
                }) as Run
            });
            (cancel, run)
        }
        GroupDialog::Server(form) => {
            let title = if form.id.is_some() {
                "Edit server"
            } else {
                "Add server"
            };
            widgets::dialog_title(ui, title);
            let wide = |text| egui::TextEdit::singleline(text).desired_width(f32::INFINITY);
            widgets::labelled(ui, "Name", wide(&mut form.name));
            let place = wide(&mut form.place).hint_text("Place ID or game link");
            widgets::labelled(ui, "Place", place);
            let link = wide(&mut form.link.0)
                .id_salt("private server link")
                .password(!form.reveal);
            let link = widgets::labelled(ui, "Private server link", link).id;
            widgets::checkbox(ui, &mut form.reveal, "Show the link");
            widgets::hint(
                ui,
                "Leave the link empty for a public place. A link that names its game needs no \
                 place.",
            );
            if let Some(why) = form.error {
                widgets::remark(ui, Icon::Error, Tone::Error, why);
            }
            let (cancel, yes) = answers(ui, Button::new("Save").primary());
            // Escape closes the dialog too, and must not leave the link behind.
            if cancel || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                forget(ui.ctx(), link);
            }
            let mut run = None;
            if yes {
                match form.server() {
                    Ok(server) => {
                        forget(ui.ctx(), link);
                        if let Some(mut pool) = data.pool(Some(form.pool)).cloned() {
                            match pool.servers.iter_mut().find(|s| s.id == server.id) {
                                Some(saved) => *saved = server,
                                None => pool.servers.push(server),
                            }
                            run = Some(Box::new(move |app: &mut App| {
                                close(app);
                                app.save_pool(pool);
                            }) as Run);
                        }
                    }
                    Err(why) => form.error = Some(why),
                }
            }
            (cancel, run)
        }
        GroupDialog::DeletePool(id) => {
            let id = *id;
            let name = data.pool(Some(id)).map_or("this pool", |p| p.name.as_str());
            widgets::dialog_title(ui, &format!("Delete {name}?"));
            widgets::text(
                ui,
                "Its servers and links are deleted. Groups that used it go back to their own \
                 games.",
            );
            let (cancel, yes) = answers(ui, Button::new("Delete").danger());
            let run = yes.then(|| {
                Box::new(move |app: &mut App| {
                    close(app);
                    app.delete_pool(id);
                }) as Run
            });
            (cancel, run)
        }
        GroupDialog::DeleteServer { pool, server } => {
            let found = data.pool(Some(*pool)).cloned();
            let server = *server;
            let name = found.as_ref().and_then(|p| {
                let server = p.servers.iter().find(|s| s.id == server)?;
                Some(server.name.clone())
            });
            let name = name.unwrap_or_else(|| "this server".to_owned());
            widgets::dialog_title(ui, &format!("Delete {name}?"));
            widgets::text(ui, "The server and its link are removed from the pool.");
            let (cancel, yes) = answers(ui, Button::new("Delete").danger());
            let run = found.filter(|_| yes).map(|mut pool| {
                pool.servers.retain(|s| s.id != server);
                Box::new(move |app: &mut App| {
                    close(app);
                    app.save_pool(pool);
                }) as Run
            });
            (cancel, run)
        }
    };
    if cancel {
        return Some(Box::new(close));
    }
    run
}
