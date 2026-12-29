//! The accounts of a group: adding them, taking them out, and the game and
//! window each one has in this group.

use std::collections::HashSet;

use eframe::egui::{self, Sense, Stroke, Ui, WidgetInfo, accesskit::Role, vec2};
use ram_core::AccountId;
use ram_core::account::{DEFAULT_GROUP, JoinTarget};
use ram_core::groups::{GroupConfig, JoinMode, pool_target};
use ram_core::instance::WindowRect;
use ram_core::schedule::may_switch_to;
use ram_watch::layout;

use super::super::running::{cell, hover_text, row, row_button, who};
use super::super::schedules::group_label;
use super::id_select;
use super::windows::place_words;
use crate::app::App;
use crate::dialog::SecretInput;
use crate::icons::Icon;
use crate::launch::{Mode, fields_of, game_target, user_target};
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Item, Status, Tone, Width};

/// The text of the fields that edit what one account does in one group.
pub(crate) struct TargetForm {
    pub group: String,
    pub account: AccountId,
    pub mode: Mode,
    pub game: String,
    /// A server ID or a private server link. The link is a secret.
    pub server: SecretInput,
    pub user: String,
    pub window: Option<WindowRect>,
    pub reveal: bool,
    pub error: Option<&'static str>,
    /// The game fields differ from what is saved.
    pub target_changed: bool,
    pub window_changed: bool,
}

impl TargetForm {
    fn new(group: &str, account: AccountId, config: &GroupConfig) -> Self {
        let target = config.places.get(&account);
        let (game, server) = target.map_or_else(Default::default, fields_of);
        let (mode, user) = match target {
            Some(JoinTarget::FollowUser { user }) => (Mode::Follow, user.to_string()),
            _ => (Mode::Game, String::new()),
        };
        Self {
            group: group.to_owned(),
            account,
            mode,
            game,
            server: SecretInput(server),
            user,
            window: config.windows.get(&account).copied(),
            reveal: false,
            error: None,
            target_changed: false,
            window_changed: false,
        }
    }

    pub fn belongs(&self, group: &str, accounts: &[AccountId]) -> bool {
        self.group == group && accounts.contains(&self.account)
    }

    /// The target the fields describe. `None` is no game of its own.
    fn target(&self) -> Result<Option<JoinTarget>, &'static str> {
        match self.mode {
            Mode::Follow => user_target(&self.user).map(Some),
            Mode::Game => game_target(&self.game, &self.server.0),
        }
    }
}

/// The panel that picks accounts to add.
#[derive(Default)]
pub(crate) struct Adding {
    pub group: String,
    pub search: String,
    pub chosen: HashSet<AccountId>,
}

impl App {
    pub(super) fn open_member(&mut self, group: &str, account: AccountId) {
        self.commit_group();
        let config = self.groups.data.config_or_default(group);
        self.groups.form = Some(TargetForm::new(group, account, &config));
    }

    /// Saves what the fields of the open account changed.
    pub(super) fn commit_member(&mut self) {
        let Some(form) = &mut self.groups.form else {
            return;
        };
        let target_changed = std::mem::take(&mut form.target_changed);
        let window_changed = std::mem::take(&mut form.window_changed);
        if !(target_changed || window_changed) {
            return;
        }
        let (id, window) = (form.account, form.window);
        let mut target = None;
        if target_changed {
            match form.target() {
                Ok(found) => {
                    form.error = None;
                    target = Some(found);
                }
                Err(why) => form.error = Some(why),
            }
        }
        let group = form.group.clone();
        // It may have left the group since the fields were opened.
        if !self.account(id).is_some_and(|a| a.is_in(&group)) {
            self.groups.form = None;
            return;
        }
        let mut config = self.groups.data.config_or_default(&group);
        match target {
            Some(Some(target)) => drop(config.places.insert(id, target)),
            Some(None) => drop(config.places.remove(&id)),
            None => {}
        }
        if window_changed {
            match window {
                Some(rect) => drop(config.windows.insert(id, rect)),
                None => drop(config.windows.remove(&id)),
            }
        }
        self.save_group(config);
    }
}

fn server_words(target: &JoinTarget) -> Option<String> {
    match target {
        JoinTarget::Place { .. } | JoinTarget::FollowUser { .. } => None,
        JoinTarget::Server { job, .. } => {
            let job = job.to_string();
            Some(format!("server {}", job.get(..8).unwrap_or(&job)))
        }
        JoinTarget::PrivateServer { .. } => Some("private server".to_owned()),
    }
}

/// Where a launch of the group sends the account, in words.
fn goes_to(app: &mut App, config: &GroupConfig, id: AccountId, turn: usize) -> String {
    let data = &app.groups.data;
    let assigned = config.assigned.get(&id).copied();
    let pool = data.pool(config.pool);
    let pooled = pool_target(pool, config.mode, turn, assigned)
        .and_then(|target| pool?.servers.iter().find(|s| s.target == target));
    if let Some(server) = pooled {
        return format!("Pool: {}", server.name);
    }
    let saved = app.account(id).and_then(|a| a.saved_target.clone());
    let own = config.places.get(&id).cloned();
    let (target, from) = match (own, saved, config.default_place) {
        (Some(own), ..) => (own, ""),
        (None, Some(saved), _) => (saved, " (saved game)"),
        (None, None, Some(place)) => (JoinTarget::Place { place }, " (default place)"),
        (None, None, None) => return "Nowhere yet: set a game".to_owned(),
    };
    let mut words = match &target {
        JoinTarget::FollowUser { .. } => "Follows a user".to_owned(),
        target => app.target_label(target),
    };
    if let Some(server) = server_words(&target) {
        words.push_str(&format!(", {server}"));
    }
    words + from
}

pub(super) fn show(app: &mut App, ui: &mut Ui, group: &str) {
    let p = widgets::palette(ui);
    let members = app.members_of(group);
    ui.horizontal(|ui| {
        ui.label(Type::Strong.text(format!("Accounts ({})", members.len())));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let add = Button::new("Add accounts").icon(Icon::Plus).quiet();
            if ui.add(add).clicked() {
                let open = app.groups.adding.as_ref();
                app.groups.adding = match open.is_some_and(|a| a.group == group) {
                    true => None,
                    false => Some(Adding {
                        group: group.to_owned(),
                        ..Adding::default()
                    }),
                };
            }
        });
    });
    adding(app, ui, group);
    let config = app.groups.data.config_or_default(group);
    let assigned = config.mode == JoinMode::Assigned;
    let pool = app.groups.data.pool(config.pool).cloned();
    let columns = [
        ("", Width::Fixed(12.0), false),
        ("Account", Width::Share(1.0), false),
        ("Goes to", Width::Share(1.3), false),
        ("Status", Width::Share(0.9), false),
        ("Window", Width::Share(0.6), false),
        ("", Width::Fixed(68.0), false),
    ];
    let widths: Vec<Width> = columns.iter().map(|c| c.1).collect();
    let mut remove = None;
    let mut edit = None;
    let mut set = None;
    // An account's place in the launch order, as the engine counts it.
    let mut turns = 0;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::table_header(ui, &columns);
            if members.is_empty() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    widgets::hint(ui, "No accounts yet. Use Add accounts.");
                });
                ui.add_space(8.0);
            }
            for &id in &members {
                let turn = turns;
                let able = app.account(id).is_some_and(|a| may_switch_to(a.state.kind));
                turns += usize::from(able);
                let Some(rect) = row(ui, theme::TABLE_ROW) else {
                    continue;
                };
                let open = app.groups.form.as_ref().is_some_and(|f| f.account == id);
                widgets::row_back(ui, rect, open, ui.rect_contains_pointer(rect));
                let cells = widgets::columns(rect, &widths);
                let goes = goes_to(app, &config, id, turn);
                let window = config
                    .windows
                    .get(&id)
                    .map_or_else(|| "Default".to_owned(), |w| place_words(*w, &app.monitors));
                let queued = app.running.stage_of(id).is_some_and(|s| !s.is_final());
                let status = if app.instances.contains_key(&id) {
                    Status::new(Icon::Play, "Running", Tone::Muted)
                } else if queued {
                    Status::new(Icon::Clock, "In the queue", Tone::Muted)
                } else {
                    app.state_status(id)
                        .unwrap_or_else(|| Status::new(Icon::Check, "Ready", Tone::Muted))
                };
                let name = app.name_of(id);
                let spoken = format!("{name}, {goes}, {}, window {window}", status.words);
                let key = ui.scope_id().with(("member", id.0));
                let area = rect.with_max_x(cells[if assigned { 2 } else { 5 }].left());
                let response = ui.interact(area, key, Sense::click());
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, &spoken));
                who(app, ui, cells[1], Some(id));
                if assigned {
                    let layout = egui::Layout::left_to_right(egui::Align::Center);
                    let builder = egui::UiBuilder::new().max_rect(cells[2]).layout(layout);
                    ui.scope_builder(builder, |ui| {
                        let servers = pool.iter().flat_map(|p| &p.servers);
                        let choices: Vec<_> = servers.map(|s| (s.id, s.name.as_str())).collect();
                        let mut chosen = config.assigned.get(&id).copied();
                        let before = chosen;
                        let label = format!("Server for {name}");
                        id_select(ui, &label, "Not assigned", &mut chosen, &choices);
                        if chosen != before {
                            set = Some((id, chosen));
                        }
                    });
                } else {
                    cell(ui, cells[2], &goes, false, p.text2);
                }
                if status.paint(ui, cells[3]) {
                    hover_text(ui, cells[3], &status.words);
                }
                cell(ui, cells[4], &window, false, p.text2);
                if response.clicked() {
                    edit = Some(id);
                }
                let button = |from_right: f32| {
                    egui::Rect::from_min_size(
                        egui::pos2(
                            cells[5].right() - from_right * theme::CONTROL - 6.0,
                            rect.center().y - theme::CONTROL / 2.0,
                        ),
                        vec2(theme::CONTROL, theme::CONTROL),
                    )
                };
                let label = format!("Edit {name}");
                if row_button(ui, button(2.0), Button::only(Icon::More, &label)) {
                    edit = Some(id);
                }
                // The default group keeps whoever is in no other one.
                let stays = group == DEFAULT_GROUP
                    && app.account(id).is_some_and(|a| a.groups().count() == 1);
                let label = format!("Remove {name} from group");
                let take = Button::only(Icon::Close, &label).enabled(!stays);
                if row_button(ui, button(1.0), take) {
                    remove = Some(id);
                }
            }
        });
    if assigned && pool.is_none() {
        widgets::hint(ui, "Choose a server pool to assign servers.");
    }
    if let Some((id, server)) = set {
        app.commit_group();
        let mut config = app.groups.data.config_or_default(group);
        match server {
            Some(server) => config.assigned.insert(id, server),
            None => config.assigned.remove(&id),
        };
        app.save_group(config);
    }
    if let Some(id) = edit {
        match &app.groups.form {
            Some(form) if form.account == id => {
                app.commit_member();
                app.groups.form = None;
            }
            _ => app.open_member(group, id),
        }
    }
    if let Some(id) = remove {
        app.set_members(group, vec![id], false);
    }
    member_editor(app, ui, group);
}

fn adding(app: &mut App, ui: &mut Ui, group: &str) {
    let Some(mut adding) = app.groups.adding.take() else {
        return;
    };
    if adding.group != group {
        return;
    }
    let p = widgets::palette(ui);
    let free: Vec<AccountId> = app
        .accounts
        .iter()
        .filter(|a| !a.is_in(group))
        .map(|a| a.id)
        .collect();
    let others: Vec<String> = app
        .all_groups()
        .into_iter()
        .filter(|other| other != group)
        .filter(|other| {
            free.iter()
                .any(|id| app.account(*id).is_some_and(|a| a.is_in(other)))
        })
        .collect();
    let mut keep = true;
    let mut add = Vec::new();
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if free.is_empty() {
                widgets::hint(ui, "Every account is already in this group.");
                return;
            }
            let edit = egui::TextEdit::singleline(&mut adding.search)
                .id_salt("search accounts to add")
                .hint_text("Search accounts")
                .desired_width(260.0);
            widgets::field(ui, edit)
                .widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search accounts"));
            let needle = adding.search.trim().to_lowercase();
            let found: Vec<(AccountId, String)> = free
                .iter()
                .map(|&id| (id, app.name_of(id)))
                .filter(|(_, name)| name.to_lowercase().contains(&needle))
                .collect();
            if found.is_empty() {
                widgets::hint(ui, "No account matches.");
            }
            egui::ScrollArea::vertical()
                .id_salt("accounts to add")
                .max_height(160.0)
                .show_rows(ui, 20.0, found.len(), |ui, shown| {
                    for (id, name) in &found[shown] {
                        let mut on = adding.chosen.contains(id);
                        if widgets::checkbox(ui, &mut on, name).changed() {
                            if on {
                                adding.chosen.insert(*id);
                            } else {
                                adding.chosen.remove(id);
                            }
                        }
                    }
                });
            ui.horizontal_wrapped(|ui| {
                let chosen: Vec<AccountId> = free
                    .iter()
                    .copied()
                    .filter(|id| adding.chosen.contains(id))
                    .collect();
                let words = format!("Add {} selected", chosen.len());
                let button = Button::new(&words).primary().enabled(!chosen.is_empty());
                if ui.add(button).clicked() {
                    add = chosen;
                    keep = false;
                }
                if ui.add(Button::new("Cancel")).clicked() {
                    keep = false;
                }
                if others.is_empty() {
                    return;
                }
                let name = "Add everyone from";
                ui.label(Type::Body.text(name));
                widgets::select(ui, name, "Choose a group", Some(160.0), |ui| {
                    for other in &others {
                        if widgets::menu_item(ui, Item::new(&group_label(other))).clicked() {
                            let from = free.iter().copied();
                            add = from
                                .filter(|id| app.account(*id).is_some_and(|a| a.is_in(other)))
                                .collect();
                            keep = false;
                        }
                    }
                });
            });
        });
    if keep {
        app.groups.adding = Some(adding);
    }
    if !add.is_empty() {
        app.set_members(group, add, true);
    }
}

/// The fields of the account whose row is open.
fn member_editor(app: &mut App, ui: &mut Ui, group: &str) {
    let Some(mut form) = app.groups.form.take() else {
        return;
    };
    if form.group != group || !app.account(form.account).is_some_and(|a| a.is_in(group)) {
        return;
    }
    // What is not being edited follows what is saved.
    if !form.window_changed {
        let saved = app.groups.data.config(group);
        form.window = saved.and_then(|c| c.windows.get(&form.account).copied());
    }
    let p = widgets::palette(ui);
    let name = app.name_of(form.account);
    let hide = app.settings.general.hide_usernames;
    let area = app.monitors.first().copied();
    let mut done = false;
    let mut editing = false;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(Type::Strong.text(format!("Where {name} goes in this group")));
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                widgets::select(ui, "Join", form.mode.name(), Some(120.0), |ui| {
                    for mode in Mode::ALL {
                        if widgets::menu_item(ui, Item::new(mode.name())).clicked() {
                            changed |= form.mode != mode;
                            form.mode = mode;
                        }
                    }
                });
                let mut field = |ui: &mut Ui, label: &str, text: &mut String, width, hide| {
                    let edit = egui::TextEdit::singleline(text)
                        .id_salt((label, form.account.0))
                        .hint_text(label)
                        .password(hide)
                        .desired_width(width);
                    let response = widgets::field(ui, edit);
                    response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, label));
                    editing |= response.has_focus();
                    (response.id, response.changed())
                };
                match form.mode {
                    Mode::Follow => {
                        let label = "User ID or profile link";
                        changed |= field(ui, label, &mut form.user, 200.0, hide).1;
                    }
                    Mode::Game => {
                        let label = "Place ID or game link";
                        changed |= field(ui, label, &mut form.game, 150.0, false).1;
                        let label = "Server ID or private server link";
                        let masked = !form.reveal;
                        let (id, edited) = field(ui, label, &mut form.server.0, 210.0, masked);
                        changed |= edited;
                        // However the fields are closed, a link must not stay
                        // in the undo history.
                        if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), id)
                        {
                            state.clear_undoer();
                            state.store(ui.ctx(), id);
                        }
                    }
                }
            });
            form.target_changed |= changed;
            if form.mode == Mode::Game {
                widgets::checkbox(ui, &mut form.reveal, "Show the server or link");
                widgets::hint(
                    ui,
                    "Leave both empty to use the account\u{2019}s saved game, or the default \
                     place of the group.",
                );
            }
            if let Some(why) = form.error {
                let words = format!("{why} The previous choice is kept until then.");
                widgets::remark(ui, Icon::Error, Tone::Error, &words);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(Type::Body.text("Window").color(p.text2));
                let before = form.window;
                match &mut form.window {
                    Some(window) => {
                        let mut number = |ui: &mut Ui, label: &str, value: egui::DragValue<'_>| {
                            let id = ui.label(Type::Secondary.text(label).color(p.text3)).id;
                            let response = ui.add(value).labelled_by(id);
                            editing |= response.dragged() || response.has_focus();
                        };
                        number(ui, "Left", egui::DragValue::new(&mut window.x));
                        number(ui, "Top", egui::DragValue::new(&mut window.y));
                        let size = |v| egui::DragValue::new(v).range(100..=20_000);
                        number(ui, "Width", size(&mut window.width));
                        number(ui, "Height", size(&mut window.height));
                        if ui.add(Button::new("Use the default").quiet()).clicked() {
                            form.window = None;
                        }
                    }
                    None => {
                        let words = "The one saved with the account";
                        ui.label(Type::Body.text(words).color(p.text3));
                        if let Some(area) = area
                            && ui.add(Button::new("Set a position").quiet()).clicked()
                        {
                            form.window = Some(layout::grid(area, 4)[0]);
                        }
                    }
                }
                form.window_changed |= form.window != before;
            });
            if ui.add(Button::new("Done")).clicked() {
                done = true;
            }
        });
    app.groups.form = Some(form);
    // A field being typed in is not saved yet.
    if done || !editing {
        app.commit_member();
    }
    if done {
        app.groups.form = None;
    }
}
