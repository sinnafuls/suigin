//! Groups: where their accounts go, launching them together and replacing
//! finished ones. Also the server pools. Changes are saved at once.

use std::sync::Arc;

use eframe::egui::{self, Ui, UiBuilder, vec2};
use ram_core::account::{JoinTarget, PlaceId};
use ram_core::groups::{GroupConfig, Grouping, JoinMode, PoolServer, ServerPool};
use ram_core::{AccountId, LaunchError};
use ram_engine::EngineError;
use uuid::Uuid;

use super::running::{row, who};
use super::schedules::group_label;
use super::{PageDef, forget};
use crate::account_list::group_names;
use crate::app::App;
use crate::background::update;
use crate::dialog::{Dialog, SecretInput};
use crate::icons::Icon;
use crate::launch::{fields_of, game_target};
use crate::theme;
use crate::widgets::{self, Button, Item, Status, Tone, section, setting_row, switch};

pub(super) const PAGE: PageDef = PageDef {
    title: "Groups",
    icon: Icon::User,
    foot: false,
    count: |_| None,
    actions: |_, _| {},
    keys: |_, _| {},
    show,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum GroupTab {
    #[default]
    Groups,
    Pools,
}

#[derive(Default)]
pub(crate) struct GroupsPage {
    /// As saved, or about to be.
    pub data: Grouping,
    pub tab: GroupTab,
    /// The group that is shown.
    pub group: Option<String>,
    /// The default place and done group being typed, and their group.
    typed: Option<Typed>,
}

struct Typed {
    group: String,
    place: String,
    done: String,
    rules: crate::draft::Rules,
}

pub(crate) enum GroupDialog {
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

pub(crate) fn mode_name(mode: JoinMode) -> &'static str {
    match mode {
        JoinMode::None => "None",
        JoinMode::RoundRobin => "Round-robin",
        JoinMode::Assigned => "Assigned",
    }
}

/// A drop-down of the joining modes.
pub(super) fn mode_select(ui: &mut Ui, mode: &mut JoinMode) {
    widgets::select(ui, "Server joining", mode_name(*mode), Some(140.0), |ui| {
        for each in [JoinMode::None, JoinMode::RoundRobin, JoinMode::Assigned] {
            if widgets::menu_item(ui, Item::new(mode_name(each))).clicked() {
                *mode = each;
            }
        }
    });
}

/// A drop-down over `(id, name)` choices with "None" first.
pub(super) fn id_select(
    ui: &mut Ui,
    name: &str,
    chosen: &mut Option<Uuid>,
    choices: &[(Uuid, &str)],
) {
    let current = choices.iter().find(|c| Some(c.0) == *chosen);
    let current = current.map_or("None", |c| c.1);
    widgets::select(ui, name, current, Some(160.0), |ui| {
        if widgets::menu_item(ui, Item::new("None")).clicked() {
            *chosen = None;
        }
        for &(id, words) in choices {
            if widgets::menu_item(ui, Item::new(words)).clicked() {
                *chosen = Some(id);
            }
        }
    });
}

impl App {
    pub(crate) fn load_groups(&mut self) {
        // A change on its way to the engine must not be undone here.
        if self
            .background
            .writing
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
        {
            return;
        }
        if let Ok(data) = self.engine.grouping() {
            self.groups.data = data;
        }
    }

    pub(crate) fn save_group(&mut self, config: GroupConfig) {
        // Only looking at a group saves nothing.
        if config == self.groups.data.config_or_default(&config.group) {
            return;
        }
        let configs = &mut self.groups.data.configs;
        match configs.iter_mut().find(|c| c.group == config.group) {
            Some(saved) => saved.clone_from(&config),
            None => configs.push(config.clone()),
        }
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.save_group_config(config).await });
    }

    /// Saves what was typed for a group.
    pub(crate) fn commit_group(&mut self) {
        let Some(typed) = self.groups.typed.take() else {
            return;
        };
        let mut config = self.groups.data.config_or_default(&typed.group);
        let place = typed.place.trim();
        config.default_place = match game_target(place, "") {
            Ok(Some(JoinTarget::Place { place })) => Some(place),
            Ok(_) => None,
            Err(why) => {
                self.warn(why, "The default place was not changed.");
                config.default_place
            }
        };
        let done = typed.done.trim();
        if done == typed.group && !done.is_empty() {
            self.warn(
                "The done group must be another group.",
                "Type another name, or leave it empty.",
            );
        } else {
            config.rotation.done_group = (!done.is_empty()).then(|| done.to_owned());
        }
        match typed.rules.policy() {
            Ok(policy) => {
                // The switch is saved at once; only the typed numbers are saved here.
                config.relaunch = ram_core::instance::RelaunchPolicy {
                    enabled: config.relaunch.enabled,
                    ..policy
                };
            }
            Err(why) => self.warn(&why, "The rejoin rules of the group were not changed."),
        }
        self.save_group(config);
    }

    pub(crate) fn launch_group(&mut self, group: String) {
        self.commit_group();
        let engine = Arc::clone(&self.engine);
        let count = self.accounts.iter().filter(|a| a.group == group).count();
        // Behind any save, so that the engine uses what is shown.
        self.background.write(async move {
            let queued = engine.launch_group(&group);
            update(move |app| match queued {
                Ok(0) => {}
                Ok(queued) => app.info(format!("Accounts in the launch queue: {queued}.")),
                Err(EngineError::Launch(LaunchError::NeedsMultiInstance)) => {
                    app.needs_multi_instance(count);
                }
                Err(error) => app.report(&error),
            })
        });
    }

    fn save_pool(&mut self, pool: ServerPool) {
        let pools = &mut self.groups.data.pools;
        match pools.iter_mut().find(|p| p.id == pool.id) {
            Some(saved) => saved.clone_from(&pool),
            None => pools.push(pool.clone()),
        }
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.save_pool(pool).await });
    }

    fn delete_pool(&mut self, id: Uuid) {
        self.groups.data.pools.retain(|p| p.id != id);
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.remove_pool(id).await });
    }
}

fn show(app: &mut App, ui: &mut Ui) {
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Frame::new().inner_margin(16).show(ui, |ui| {
                ui.set_width(ui.available_width().min(720.0));
                widgets::tabs(
                    ui,
                    &mut app.groups.tab,
                    &[
                        (GroupTab::Groups, "Group settings"),
                        (GroupTab::Pools, "Server pools"),
                    ],
                );
                match app.groups.tab {
                    GroupTab::Groups => group(app, ui),
                    GroupTab::Pools => pools(app, ui),
                }
            });
        });
}

fn group(app: &mut App, ui: &mut Ui) {
    let names = group_names(&app.accounts);
    if names.is_empty() {
        ui.add_space(8.0);
        widgets::text(ui, "Add an account to set up groups.");
        return;
    }
    if !app.groups.group.as_ref().is_some_and(|g| names.contains(g)) {
        app.groups.group = names.first().cloned();
    }
    let Some(group) = app.groups.group.clone() else {
        return;
    };
    let mut chosen = None;
    let mut launch = false;
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        widgets::select(ui, "Group", &group_label(&group), Some(220.0), |ui| {
            for name in &names {
                if widgets::menu_item(ui, Item::new(&group_label(name))).clicked() {
                    chosen = Some(name.clone());
                }
            }
        });
        let button = Button::new("Launch group").icon(Icon::Play).primary();
        launch = ui.add(button).clicked();
    });
    if let Some(chosen) = chosen {
        app.commit_group();
        app.groups.group = Some(chosen);
        return;
    }

    let mut config = app.groups.data.config_or_default(&group);
    let typed = app.groups.typed.take().filter(|t| t.group == group);
    let changed_before = typed.is_some();
    let mut typed = typed.unwrap_or_else(|| Typed {
        group: group.clone(),
        place: config
            .default_place
            .map_or_else(String::new, |p: PlaceId| p.to_string()),
        done: config.rotation.done_group.clone().unwrap_or_default(),
        rules: crate::draft::Rules::of(&config.relaunch),
    });
    let (mut editing, mut changed) = (false, false);
    let mut field = |ui: &mut Ui, label: egui::Id, hint: &str, text: &mut String| {
        ui.set_min_width(180.0);
        let edit = egui::TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(180.0)
            .min_size(egui::vec2(180.0, 0.0));
        let response = widgets::field(ui, edit).labelled_by(label);
        editing |= response.has_focus();
        changed |= response.changed();
    };
    section(ui, "Launching", |ui| {
        setting_row(
            ui,
            "Default place",
            "For accounts without a saved game.",
            |ui, label| field(ui, label, "Place ID or game link", &mut typed.place),
        );
        setting_row(
            ui,
            "Server joining",
            "How accounts are spread over the servers of the pool.",
            |ui, _| mode_select(ui, &mut config.mode),
        );
        setting_row(ui, "Server pool", "", |ui, _| {
            let pools = app.groups.data.pools.iter();
            let choices: Vec<_> = pools.map(|p| (p.id, p.name.as_str())).collect();
            id_select(ui, "Server pool", &mut config.pool, &choices);
        });
    });
    section(ui, "Rejoin", |ui| {
        setting_row(
            ui,
            "Rejoin",
            "Start an account again when its Roblox closes unexpectedly.",
            |ui, _| {
                let name = "Auto-rejoin";
                switch(ui, &mut config.relaunch.enabled, name);
            },
        );
        for (name, hint, value, salt) in [
            ("Attempts", "5", &mut typed.rules.attempts, "group attempts"),
            (
                "Wait (s)",
                "60",
                &mut typed.rules.cooldown_secs,
                "group cooldown",
            ),
            (
                "Reset (min)",
                "10",
                &mut typed.rules.reset_mins,
                "group reset",
            ),
            (
                "Quiet from",
                "23:00",
                &mut typed.rules.quiet_from,
                "group quiet from",
            ),
            (
                "Quiet until",
                "07:00",
                &mut typed.rules.quiet_until,
                "group quiet until",
            ),
        ] {
            let _ = salt;
            setting_row(
                ui,
                name,
                "For accounts that follow the group.",
                |ui, label| {
                    field(ui, label, hint, value);
                },
            );
        }
    });
    section(ui, "Finished accounts", |ui| {
        setting_row(
            ui,
            "Replace finished accounts",
            "When a script marks one as done, close it and start the next.",
            |ui, _| {
                let name = "Replace finished accounts";
                switch(ui, &mut config.rotation.enabled, name);
            },
        );
        setting_row(
            ui,
            "Done group",
            "Finished accounts move here. Empty keeps them in the group.",
            |ui, label| field(ui, label, "For example Done", &mut typed.done),
        );
    });
    let typing = changed_before || changed;
    app.save_group(config.clone());
    if typing {
        app.groups.typed = Some(typed);
        if !editing {
            app.commit_group();
        }
    }
    members(app, ui, &group, &config);
    if launch {
        app.launch_group(group);
    }
}

fn members(app: &mut App, ui: &mut Ui, group: &str, config: &GroupConfig) {
    let members: Vec<AccountId> = app
        .accounts
        .iter()
        .filter(|a| a.group == group)
        .map(|a| a.id)
        .collect();
    let assigned = config.mode == JoinMode::Assigned;
    let pool = app.groups.data.pool(config.pool).cloned();
    let mut set = None;
    section(ui, &format!("Accounts ({})", members.len()), |ui| {
        for id in members {
            let Some(rect) = row(ui, theme::TABLE_ROW) else {
                continue;
            };
            let rect = rect.shrink2(vec2(12.0, 0.0));
            let name_width = rect.width() * 0.34;
            who(app, ui, rect.with_max_x(rect.left() + name_width), Some(id));
            let status_area = egui::Rect::from_min_max(
                egui::pos2(rect.left() + name_width + 8.0, rect.top()),
                egui::pos2(rect.left() + name_width * 1.9, rect.bottom()),
            );
            let queued = app.running.stage_of(id).is_some_and(|s| !s.is_final());
            let status = if app.instances.contains_key(&id) {
                Status::new(Icon::Play, "Running", Tone::Muted)
            } else if queued {
                Status::new(Icon::Clock, "In the queue", Tone::Muted)
            } else {
                app.state_status(id)
                    .unwrap_or_else(|| Status::new(Icon::Check, "Ready", Tone::Muted))
            };
            status.paint(ui, status_area);
            if !assigned {
                continue;
            }
            let area = rect.with_min_x(status_area.right() + 8.0);
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            let builder = UiBuilder::new().max_rect(area).layout(layout);
            ui.scope_builder(builder, |ui| {
                let servers = pool.iter().flat_map(|p| &p.servers);
                let choices: Vec<_> = servers.map(|s| (s.id, s.name.as_str())).collect();
                let mut chosen = config.assigned.get(&id).copied();
                let before = chosen;
                let name = format!("Server for {}", app.name_of(id));
                id_select(ui, &name, &mut chosen, &choices);
                if chosen != before {
                    set = Some((id, chosen));
                }
            });
        }
    });
    if assigned && pool.is_none() {
        widgets::hint(ui, "Choose a server pool to assign servers.");
    }
    if let Some((id, server)) = set {
        let mut config = config.clone();
        match server {
            Some(server) => config.assigned.insert(id, server),
            None => config.assigned.remove(&id),
        };
        app.save_group(config);
    }
}

fn pools(app: &mut App, ui: &mut Ui) {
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
            "A pool is a named list of places and private servers that groups and sessions \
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

pub(super) fn dialog(app: &App, ui: &mut Ui, dialog: &mut GroupDialog) -> Option<Run> {
    let data = &app.groups.data;
    let (cancel, run): (bool, Option<Run>) = match dialog {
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
                "Its servers and links are deleted. Groups and sessions that used it go back \
                 to their own games.",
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
