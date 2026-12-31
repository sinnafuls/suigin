//! Groups: which accounts start together, where each goes and where its
//! window belongs. Also the server pools. Changes are saved at once.

mod dialogs;
mod hotkey;
mod members;
mod server;
pub(crate) mod windows;

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, Align2, Pos2, Rect, Sense, Ui, WidgetInfo, accesskit::Role, vec2};
use ram_core::account::{DEFAULT_GROUP, JoinTarget, PlaceId};
use ram_core::groups::{GroupConfig, Grouping, JoinMode, ServerPool, ServerStrategy};
use ram_core::schedule::may_switch_to;
use ram_core::{AccountId, Explanation, LaunchError, LaunchStage};
use ram_engine::EngineError;
use uuid::Uuid;

pub(super) use dialogs::dialog;
pub(crate) use dialogs::{GroupDialog, ServerForm};
#[cfg(test)]
pub(crate) use hotkey::hotkey_text;
pub(crate) use members::{Adding, TargetForm};

use super::PageDef;
use super::running::{queue_head, queue_header, queue_rows, row, row_button};
use super::schedules::group_label;
use crate::account_list::all_group_names;
use crate::app::{App, Page};
use crate::background::update;
use crate::dialog::Dialog;
use crate::icons::Icon;
use crate::launch::game_target;
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Item, section, setting_row, switch};

pub(super) const PAGE: PageDef = PageDef {
    title: "Groups",
    icon: Icon::User,
    foot: false,
    count: |_| None,
    actions,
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
    /// The fields of one account of a group.
    pub form: Option<TargetForm>,
    /// The panel that picks accounts to add, and its group.
    pub adding: Option<Adding>,
    /// The hotkey field waits for keys.
    pub recording: bool,
    /// A new name is being saved. Nothing can be edited under the old one.
    renaming: bool,
    pub hotkey_error: Option<Explanation>,
    pub layout: windows::Layout,
    pub monitor: usize,
    /// What was launched from here, to show its progress.
    started: HashMap<String, Vec<AccountId>>,
}

impl GroupsPage {
    fn open(&mut self, group: Option<String>) {
        self.group = group;
        self.form = None;
        self.adding = None;
        self.recording = false;
        self.hotkey_error = None;
    }
}

struct Typed {
    group: String,
    place: String,
    done: String,
    region: String,
    fps: String,
    rules: crate::draft::Rules,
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

    /// Every group, those without an account too, in display order.
    pub(crate) fn all_groups(&self) -> Vec<String> {
        all_group_names(&self.accounts, &self.groups.data)
    }

    /// The accounts of a group, in list order.
    pub(crate) fn members_of(&self, group: &str) -> Vec<AccountId> {
        let members = self.accounts.iter().filter(|a| a.is_in(group));
        members.map(|a| a.id).collect()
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
        self.commit_member();
        let Some(typed) = self.groups.typed.take() else {
            return;
        };
        // Saving under a name that is gone would bring the group back.
        if !self.all_groups().contains(&typed.group) {
            return;
        }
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
        } else if !done.is_empty() && config.rotation.source_group.as_deref() == Some(done) {
            self.warn(
                "Finished accounts cannot go to the group replacements come from.",
                "Type another name, or leave it empty.",
            );
        } else {
            config.rotation.done_group = (!done.is_empty()).then(|| done.to_owned());
        }
        typed.region.trim().clone_into(&mut config.server_region);
        match crate::draft::fps_cap(&typed.fps) {
            Ok(None) => config.fps_cap = None,
            Ok(Some(cap)) if (5..=240).contains(&cap) => config.fps_cap = Some(cap),
            Ok(Some(_)) => self.warn(
                "The frame rate cap must be between 5 and 240.",
                "The group's frame rate cap was not changed.",
            ),
            Err(why) => self.warn(why, "The group's frame rate cap was not changed."),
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

    pub(crate) fn select_group(&mut self, group: String) {
        if self.groups.group.as_ref() != Some(&group) {
            self.commit_group();
            self.groups.open(Some(group));
        }
    }

    /// Adds accounts to a group or takes them out. Their other groups stay.
    pub(crate) fn set_members(&mut self, group: &str, ids: Vec<AccountId>, member: bool) {
        // What was typed goes first, so that it cannot bring back what this removes.
        self.commit_group();
        for account in self.accounts.iter_mut().filter(|a| ids.contains(&a.id)) {
            if member {
                account.join(group);
            } else {
                account.leave(group);
            }
        }
        let config = self.groups.data.config_mut(group);
        if !member {
            config.assigned.retain(|id, _| !ids.contains(id));
            config.places.retain(|id, _| !ids.contains(id));
            config.windows.retain(|id, _| !ids.contains(id));
            if self
                .groups
                .form
                .as_ref()
                .is_some_and(|f| f.belongs(group, &ids))
            {
                self.groups.form = None;
            }
        }
        let (engine, group) = (Arc::clone(&self.engine), group.to_owned());
        self.change(async move { engine.set_members(&group, &ids, member).await });
    }

    /// Saves a new name, or a new group, and shows it.
    fn name_group(&mut self, old: Option<String>, name: String) {
        self.commit_group();
        self.save_draft();
        self.groups.form = None;
        self.groups.adding = None;
        self.groups.renaming = old.is_some();
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = match &old {
                Some(old) => engine.rename_group(old, &name).await,
                None => engine.create_group(&name).await,
            };
            update(move |app| {
                app.groups.renaming = false;
                if let Some(name) = app.saved(done) {
                    if let Some(old) = old {
                        app.renamed_group(&old, &name);
                    }
                    app.groups.tab = GroupTab::Groups;
                    app.groups.open(Some(name));
                }
                app.refetch();
            })
        });
    }

    /// What still carries the old name here would bring it back when saved.
    fn renamed_group(&mut self, old: &str, new: &str) {
        if let Some(draft) = &mut self.draft {
            for values in [&mut draft.original, &mut draft.now] {
                if values.group == old {
                    new.clone_into(&mut values.group);
                }
            }
        }
        if let Some(started) = self.groups.started.remove(old) {
            self.groups.started.insert(new.to_owned(), started);
        }
        if self.collapsed.remove(old) {
            self.collapsed.insert(new.to_owned());
        }
    }

    pub(crate) fn delete_group(&mut self, group: String) {
        self.commit_group();
        self.save_draft();
        for account in &mut self.accounts {
            account.leave(&group);
        }
        self.groups.data.remove(&group);
        self.groups.started.remove(&group);
        if self.groups.group.as_ref() == Some(&group) {
            self.groups.open(None);
        }
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.remove_group(&group).await });
    }

    /// A name no group has yet.
    fn free_group_name(&self) -> String {
        let taken = self.all_groups();
        (1..)
            .map(|n| format!("Group {n}"))
            .find(|name| !taken.iter().any(|t| t.eq_ignore_ascii_case(name)))
            .unwrap_or_default()
    }

    pub(crate) fn ask_new_group(&mut self) {
        self.commit_group();
        let name = self.free_group_name();
        self.dialog = Some(Dialog::Groups(GroupDialog::Name { old: None, name }));
    }

    /// A group of what is running now.
    pub(crate) fn group_of_running(&mut self) {
        self.commit_group();
        let name = self.free_group_name();
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let made = engine.group_from_running(&name).await;
            update(move |app| match made {
                Ok(name) => {
                    if app.page != Page::Groups {
                        app.open_page(Page::Groups);
                    }
                    app.groups.tab = GroupTab::Groups;
                    app.groups.open(Some(name));
                    app.refetch();
                }
                Err(error) => app.report(&error),
            })
        });
    }

    pub(crate) fn launch_group(&mut self, group: String) {
        self.commit_group();
        // What the engine will queue, to show where each goes.
        let able = self
            .accounts
            .iter()
            .filter(|a| a.is_in(&group) && may_switch_to(a.state.kind));
        let jobs: Vec<(AccountId, JoinTarget)> = able
            .enumerate()
            .filter(|(_, a)| !a.protected && !self.instances.contains_key(&a.id))
            .filter_map(|(turn, a)| {
                let saved = a.saved_target.as_ref();
                let target = self.groups.data.group_target(&group, a.id, turn, saved)?;
                Some((a.id, target))
            })
            .collect();
        let accounts: Vec<AccountId> = jobs.iter().map(|j| j.0).collect();
        self.running.will_launch(&jobs);
        let engine = Arc::clone(&self.engine);
        // Behind any save, so that the engine uses what is shown.
        self.background.write(async move {
            let queued = engine.launch_group(&group);
            update(move |app| match queued {
                // With nothing to start, the engine says why itself.
                Ok(0) => {}
                Ok(queued) => {
                    app.info(format!("Accounts in the launch queue: {queued}."));
                    app.groups.started.insert(group, accounts);
                }
                Err(EngineError::Launch(LaunchError::NeedsMultiInstance)) => {
                    app.needs_multi_instance(accounts.len());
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

fn actions(app: &mut App, ui: &mut Ui) {
    let from = Button::new("From running clients")
        .icon(Icon::Copy)
        .enabled(app.running.len() > 0);
    if ui.add(from).clicked() {
        app.group_of_running();
    }
    if ui.add(Button::new("New group").icon(Icon::Plus)).clicked() {
        app.ask_new_group();
    }
}

fn show(app: &mut App, ui: &mut Ui) {
    let before = app.groups.tab;
    let mut tab = before;
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::tabs(
                ui,
                &mut tab,
                &[
                    (GroupTab::Groups, "Group settings"),
                    (GroupTab::Pools, "Server pools"),
                ],
            );
        });
    if tab != before {
        app.commit_group();
        app.groups.tab = tab;
        app.groups.recording = false;
    }
    if app.groups.renaming {
        ui.disable();
    }
    match app.groups.tab {
        GroupTab::Groups => groups(app, ui),
        GroupTab::Pools => {
            egui::ScrollArea::vertical()
                .id_salt("pools")
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(16, 0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width().min(720.0));
                            dialogs::pools(app, ui);
                        });
                });
        }
    }
}

fn groups(app: &mut App, ui: &mut Ui) {
    let names = app.all_groups();
    if names.is_empty() {
        ui.add_space(64.0);
        ui.vertical_centered(|ui| {
            widgets::text(ui, "There are no groups yet.");
            widgets::hint(
                ui,
                "A group launches several accounts together, each in its own game and window.",
            );
            if ui.add(Button::new("Create a group").primary()).clicked() {
                app.ask_new_group();
            }
        });
        return;
    }
    if !app.groups.group.as_ref().is_some_and(|g| names.contains(g)) {
        app.groups.open(names.first().cloned());
    }
    let p = widgets::palette(ui);
    let width = if app.narrow { 180.0 } else { 232.0 };
    egui::Panel::left("group list")
        .resizable(false)
        .exact_size(width)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.background).inner_margin(8))
        .show(ui, |ui| {
            let edge = ui.clip_rect();
            ui.painter()
                .vline(edge.right() - 0.5, edge.y_range(), (1.0, p.border));
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical()
                .id_salt("groups")
                .auto_shrink(false)
                .show(ui, |ui| list(app, ui, &names));
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("group", app.groups.group.clone()))
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(16, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width().min(760.0));
                            if let Some(group) = app.groups.group.clone() {
                                ui.push_id(&group, |ui| editor(app, ui, &group));
                            }
                        });
                });
        });
}

/// How the last launch of a group is going, when it is not all done.
fn progress(app: &App, group: &str) -> Option<(String, bool)> {
    let accounts = app.groups.started.get(group)?;
    let stages: Vec<&LaunchStage> = accounts
        .iter()
        .filter_map(|a| app.running.stage_of(*a))
        .collect();
    let failed = stages
        .iter()
        .filter(|s| matches!(s, LaunchStage::Failed { .. }))
        .count();
    let waiting = stages.iter().any(|s| !s.is_final());
    if !waiting && failed == 0 {
        return None;
    }
    let started = stages
        .iter()
        .filter(|s| matches!(s, LaunchStage::Started { .. }))
        .count();
    let mut words = if waiting {
        format!("Starting {started} of {}", accounts.len())
    } else {
        format!("Started {started} of {}", accounts.len())
    };
    if failed > 0 {
        words.push_str(&format!(", {failed} failed"));
    }
    Some((words, failed > 0))
}

fn count_words(count: usize) -> String {
    if count == 1 {
        "1 account".to_owned()
    } else {
        format!("{count} accounts")
    }
}

fn list(app: &mut App, ui: &mut Ui, names: &[String]) {
    let p = widgets::palette(ui);
    let mut select = None;
    let mut launch = None;
    for group in names {
        let Some(rect) = row(ui, 44.0) else {
            continue;
        };
        let on = app.groups.group.as_ref() == Some(group);
        let name_area = rect.with_max_x(rect.right() - theme::CONTROL - 8.0);
        let id = ui.scope_id().with(("group row", group));
        let response = ui.interact(name_area, id, Sense::click());
        let count = app.members_of(group).len();
        let mut under = count_words(count);
        let mut tone = p.text3;
        if let Some((words, failed)) = progress(app, group) {
            under = words;
            if failed {
                tone = p.warning;
            }
        }
        let name = group_label(group);
        let config = app.groups.data.config(group);
        let hotkey = config.and_then(|c| c.hotkey.as_deref()).unwrap_or("");
        let hotkey = hotkey.replace('+', " ");
        let spoken = format!("Group {name}, {under} {hotkey}");
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &spoken));
        if on || response.hovered() {
            let fill = if on { p.selected } else { p.hover };
            ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
        }
        widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        let (_, key) = widgets::line(
            ui.painter(),
            Pos2::new(name_area.right() - 2.0, rect.top() + 31.0),
            Align2::RIGHT_CENTER,
            name_area.width() * 0.5,
            &hotkey,
            Type::Secondary,
            p.text3,
        );
        widgets::line(
            ui.painter(),
            Pos2::new(rect.left() + 10.0, rect.top() + 14.0),
            Align2::LEFT_CENTER,
            name_area.width() - 12.0,
            &name,
            Type::Strong,
            p.text,
        );
        widgets::line(
            ui.painter(),
            Pos2::new(rect.left() + 10.0, rect.top() + 31.0),
            Align2::LEFT_CENTER,
            key.left() - rect.left() - 16.0,
            &under,
            Type::Secondary,
            tone,
        );
        if response.clicked() {
            select = Some(group.clone());
        }
        let area = Rect::from_center_size(
            Pos2::new(rect.right() - 8.0 - theme::CONTROL / 2.0, rect.center().y),
            vec2(theme::CONTROL, theme::CONTROL),
        );
        let label = format!("Launch {name}");
        let play = Button::only(Icon::Play, &label).enabled(count > 0);
        if row_button(ui, area, play) {
            launch = Some(group.clone());
        }
    }
    if let Some(group) = select {
        app.select_group(group);
    }
    if let Some(group) = launch {
        app.select_group(group.clone());
        app.launch_group(group);
    }
}

enum Asked {
    Launch,
    Rename,
    Delete,
}

/// The essentials first: the accounts, where they go and the launch button.
fn editor(app: &mut App, ui: &mut Ui, group: &str) {
    ui.spacing_mut().item_spacing.y = 8.0;
    let members = app.members_of(group);
    let name = group_label(group);
    // The one that holds the accounts that are in no other group.
    let default = group == DEFAULT_GROUP;
    let mut asked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        ui.add(egui::Label::new(Type::Page.text(&name)).truncate());
        let launch = Button::new("Launch group")
            .icon(Icon::Play)
            .primary()
            .enabled(!members.is_empty());
        if ui.add(launch).clicked() {
            asked = Some(Asked::Launch);
        }
        if ui.add(Button::new("Rename").enabled(!default)).clicked() {
            asked = Some(Asked::Rename);
        }
        let delete = Button::new("Delete").danger().enabled(!default);
        if ui.add(delete).clicked() {
            asked = Some(Asked::Delete);
        }
    });
    let queued: Vec<AccountId> = app
        .groups
        .started
        .get(group)
        .map(|all| {
            all.iter()
                .copied()
                .filter(|id| app.running.stage_of(*id).is_some())
                .collect()
        })
        .unwrap_or_default();
    if !queued.is_empty() {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            queue_head(app, ui, "Starting", &queued, false);
            queue_header(ui);
            queue_rows(app, ui, &queued);
        });
    }
    members::show(app, ui, group);
    settings(app, ui, group);
    hotkey::section(app, ui, group);
    windows::show(app, ui, group);
    ui.add_space(12.0);
    match asked {
        Some(Asked::Launch) => app.launch_group(group.to_owned()),
        Some(Asked::Rename) => {
            app.commit_group();
            app.dialog = Some(Dialog::Groups(GroupDialog::Name {
                old: Some(group.to_owned()),
                name: group.to_owned(),
            }));
        }
        Some(Asked::Delete) => {
            app.commit_group();
            app.dialog = Some(Dialog::Groups(GroupDialog::Delete(group.to_owned())));
        }
        None => {}
    }
}

/// Where the accounts go, rejoining and finished accounts.
fn settings(app: &mut App, ui: &mut Ui, group: &str) {
    let names = app.all_groups();
    let mut manage = false;
    let regions = app.settings.regions.on();
    let mut config = app.groups.data.config_or_default(group);
    let typed = app.groups.typed.take().filter(|t| t.group == group);
    let changed_before = typed.is_some();
    let mut typed = typed.unwrap_or_else(|| Typed {
        group: group.to_owned(),
        place: config
            .default_place
            .map_or_else(String::new, |p: PlaceId| p.to_string()),
        done: config.rotation.done_group.clone().unwrap_or_default(),
        region: config.server_region.clone(),
        fps: config.fps_cap.map(|c| c.to_string()).unwrap_or_default(),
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
    section(ui, "Where they go", |ui| {
        setting_row(
            ui,
            "Default place",
            "For accounts without a game of their own or a saved one.",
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
            id_select(ui, "Server pool", "None", &mut config.pool, &choices);
        });
        setting_row(
            ui,
            "Pools",
            "Named lists of places and private servers.",
            |ui, _| manage = ui.add(Button::new("Manage server pools")).clicked(),
        );
        server::strategy_row(ui, &mut config);
        if regions && config.server_strategy != ServerStrategy::Off {
            setting_row(
                ui,
                "Only in region",
                "Part of the region as the Games page shows it. Asks the lookup service at \
                 launch. Empty is anywhere.",
                |ui, label| field(ui, label, "For example Frankfurt", &mut typed.region),
            );
        }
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
        for (name, hint, value) in [
            ("Attempts", "5", &mut typed.rules.attempts),
            ("Wait (s)", "60", &mut typed.rules.cooldown_secs),
            ("Reset (min)", "10", &mut typed.rules.reset_mins),
            ("Quiet from", "23:00", &mut typed.rules.quiet_from),
            ("Quiet until", "07:00", &mut typed.rules.quiet_until),
        ] {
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
            "Replacements come from",
            "A replacement joins this group.",
            |ui, _| {
                let source = &mut config.rotation.source_group;
                let own = "This group";
                let current = source
                    .as_deref()
                    .map_or_else(|| own.to_owned(), group_label);
                let done = config.rotation.done_group.as_deref();
                widgets::select(ui, "Replacements from", &current, Some(170.0), |ui| {
                    if widgets::menu_item(ui, Item::new(own)).clicked() {
                        *source = None;
                    }
                    let others = names.iter().filter(|n| *n != group);
                    for other in others.filter(|n| Some(n.as_str()) != done) {
                        if widgets::menu_item(ui, Item::new(&group_label(other))).clicked() {
                            *source = Some(other.clone());
                        }
                    }
                });
            },
        );
        setting_row(
            ui,
            "Done group",
            "Finished accounts move here. Empty keeps them in the group.",
            |ui, label| field(ui, label, "For example Done", &mut typed.done),
        );
    });
    section(ui, "Performance", |ui| {
        setting_row(
            ui,
            "Split the processors",
            "Each open client of the group gets an even share of this PC's processors. An \
             account with a processor limit of its own keeps that.",
            |ui, _| {
                let name = "Split the processors";
                switch(ui, &mut config.split_processors, name);
            },
        );
        setting_row(
            ui,
            "Frame rate cap",
            "For the clients of this group that have none of their own. Empty uses the \
             default cap; 5 to 240.",
            |ui, label| field(ui, label, "From Settings", &mut typed.fps),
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
    if manage {
        app.commit_group();
        app.groups.tab = GroupTab::Pools;
    }
}

fn mode_name(mode: JoinMode) -> &'static str {
    match mode {
        JoinMode::None => "None",
        JoinMode::RoundRobin => "Round-robin",
        JoinMode::Assigned => "Assigned",
    }
}

/// A drop-down of the joining modes.
fn mode_select(ui: &mut Ui, mode: &mut JoinMode) {
    widgets::select(ui, "Server joining", mode_name(*mode), Some(140.0), |ui| {
        for each in [JoinMode::None, JoinMode::RoundRobin, JoinMode::Assigned] {
            if widgets::menu_item(ui, Item::new(mode_name(each))).clicked() {
                *mode = each;
            }
        }
    });
}

/// A drop-down over `(id, name)` choices with "None" first.
fn id_select(
    ui: &mut Ui,
    name: &str,
    empty: &str,
    chosen: &mut Option<Uuid>,
    choices: &[(Uuid, &str)],
) {
    let current = choices.iter().find(|c| Some(c.0) == *chosen);
    let current = current.map_or(empty, |c| c.1);
    widgets::select(ui, name, current, Some(160.0), |ui| {
        if widgets::menu_item(ui, Item::new(empty)).clicked() {
            *chosen = None;
        }
        for &(id, words) in choices {
            if widgets::menu_item(ui, Item::new(words)).clicked() {
                *chosen = Some(id);
            }
        }
    });
}
