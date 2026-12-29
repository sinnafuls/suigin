//! The side panel and the actions on selected accounts.

use eframe::egui::{self, Align2, Sense, Ui, containers::menu::SubMenu, vec2};
use ram_core::account::{DEFAULT_GROUP, GroupKey, MAX_ALIAS_CHARS, MAX_DESCRIPTION_CHARS};
use ram_core::instance::{ProcessPriority, WindowRect};
use ram_core::{Account, AccountId};

use crate::account_list::{gives_away, last_used_text, profile_link, shown_name};
use crate::account_state;
use crate::app::{App, PanelTab, Zone};
use crate::browser;
use crate::clipboard::SecretKind;
use crate::dialog::Dialog;
use crate::draft::{Draft, RestartMode, Values};
use crate::icons::Icon;
use crate::theme::{self, Type};
use crate::view::form_row;
use crate::widgets::{self, Button, Item};

const LABEL: f32 = 88.0;

#[derive(Clone, Copy)]
pub(crate) enum Copy {
    Username,
    UserId,
    ProfileLink,
}

impl App {
    /// One line for each selected account.
    pub(crate) fn copy(&mut self, ctx: &egui::Context, what: Copy) {
        let lines: Vec<String> = self
            .selected()
            .into_iter()
            .filter_map(|id| self.account(id))
            .filter_map(|account| match what {
                Copy::Username => Some(account.username.clone()),
                Copy::UserId => (account.user_id.0 != 0).then(|| account.user_id.to_string()),
                Copy::ProfileLink => profile_link(account),
            })
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            self.warn(
                "There is nothing to copy.",
                "These accounts have no user ID yet.",
            );
            return;
        }
        ctx.copy_text(lines.join("\n"));
        let count = lines.len();
        self.info(match what {
            Copy::Username => format!("Copied {count} username(s)."),
            Copy::UserId => format!("Copied {count} user ID(s)."),
            Copy::ProfileLink => format!("Copied {count} profile link(s)."),
        });
    }

    /// The row menu, also reached from the side panel.
    pub(crate) fn account_menu(&mut self, ui: &mut Ui) {
        let ids = self.selected();
        let one = self.selection.only();
        let some = !ids.is_empty();
        ui.set_width(260.0);
        ui.spacing_mut().item_spacing.y = 0.0;

        let launch = widgets::menu_item(
            ui,
            Item::new("Launch")
                .icon(Icon::Play)
                .end("Enter")
                .enabled(some),
        );
        // A sizing pass cannot take the keyboard.
        if !ui.is_sizing_pass() && std::mem::take(&mut self.menu_focus) {
            launch.request_focus();
        }
        if launch.clicked() {
            self.launch_selected();
        }
        let to = Item::new("Launch to\u{2026}")
            .icon(Icon::Games)
            .enabled(some);
        if widgets::menu_item(ui, to).clicked() {
            self.open_accounts();
            self.zone = Zone::LaunchBar;
            self.access.focus_target = true;
        }
        crate::join::menu(self, ui, &ids);
        let waiting: Vec<AccountId> = ids
            .iter()
            .copied()
            .filter(|id| self.stages.contains_key(id))
            .collect();
        if !waiting.is_empty()
            && widgets::menu_item(ui, Item::new("Cancel launch").icon(Icon::Close)).clicked()
        {
            for id in waiting {
                self.cancel_launch(id);
            }
        }
        self.client_items(ui, &ids);
        let edit = Item::new("Edit").icon(Icon::User).end("F2").enabled(some);
        if widgets::menu_item(ui, edit).clicked() {
            self.edit_alias();
        }
        if ids.len() > 1
            && widgets::menu_item(ui, Item::new("Edit selected\u{2026}").icon(Icon::List)).clicked()
        {
            self.open_batch_edit();
        }
        ui.separator();
        let item = |text, icon, enabled| Item::new(text).icon(icon).enabled(enabled);
        let quick = item("Quick Log In\u{2026}", Icon::Key, one.is_some()).end("Ctrl L");
        if widgets::menu_item(ui, quick).clicked()
            && let Some(id) = one
        {
            self.open_quick_login(id);
        }
        let again = item(
            "Sign in again with a cookie\u{2026}",
            Icon::Refresh,
            one.is_some(),
        );
        if widgets::menu_item(ui, again).clicked() {
            self.open_cookie(one);
        }
        let again = item(
            "Sign in again with a browser\u{2026}",
            Icon::Refresh,
            one.is_some(),
        );
        if widgets::menu_item(ui, again).clicked() {
            self.open_browser_sign_in(one);
        }
        let open = item("Open browser", Icon::External, one.is_some());
        if widgets::menu_item(ui, open).clicked()
            && let Some(id) = one
        {
            self.open_browser(id, browser::HOME);
        }
        let at = item("Open browser at\u{2026}", Icon::External, some);
        if widgets::menu_item(ui, at).clicked() {
            self.open_browser_at_dialog();
        }
        let temporary = item("Open a temporary browser", Icon::External, one.is_some());
        if widgets::menu_item(ui, temporary).clicked()
            && let Some(id) = one
        {
            self.open_temporary_browser(id);
        }
        let clear = item("Clear its browser", Icon::Trash, one.is_some());
        if widgets::menu_item(ui, clear).clicked()
            && let Some(id) = one
        {
            self.clear_browser(id);
        }
        if widgets::menu_item(ui, item("Check sign-in", Icon::OkCircle, some)).clicked() {
            self.check_health(ids.clone());
        }
        self.done_item(ui, &ids);
        self.protect_item(ui, &ids);
        if widgets::menu_item(ui, item("Export\u{2026}", Icon::Download, some)).clicked() {
            self.open_export();
        }
        let out = item("Sign out other sessions\u{2026}", Icon::Ban, one.is_some());
        if widgets::menu_item(ui, out).clicked()
            && let Some(id) = one
        {
            self.dialog = Some(Dialog::SignOutOthers(id));
        }
        let tools = item("Account tools", Icon::Shield, one.is_some());
        if widgets::menu_item(ui, tools).clicked()
            && let Some(id) = one
        {
            self.open_tools(id);
        }
        ui.separator();
        let add = widgets::menu_item(ui, item("Add to group", Icon::Plus, some).submenu());
        SubMenu::new().show(ui, &add, |ui| {
            // Those that not all of the selected accounts are in yet.
            let groups: Vec<String> = self
                .all_groups()
                .into_iter()
                .filter(|group| {
                    ids.iter()
                        .any(|id| self.account(*id).is_some_and(|a| !a.is_in(group)))
                })
                .collect();
            ui.set_width(200.0);
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    if groups.is_empty() {
                        widgets::hint(ui, "In every group. Make one on the Groups page.");
                    }
                    for group in groups {
                        let name = GroupKey::parse(&group).name;
                        if widgets::menu_item(ui, Item::new(&name)).clicked() {
                            self.set_members(&group, ids.clone(), true);
                        }
                    }
                });
        });
        let group = widgets::menu_item(ui, item("Move to group", Icon::Folder, some).submenu());
        SubMenu::new().show(ui, &group, |ui| {
            let mut groups = self.all_groups();
            if !groups.iter().any(|g| g == DEFAULT_GROUP) {
                groups.push(DEFAULT_GROUP.to_owned());
            }
            ui.set_width(200.0);
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for group in groups {
                        let name = GroupKey::parse(&group).name;
                        if widgets::menu_item(ui, Item::new(&name)).clicked() {
                            self.move_to_group(ids.clone(), group);
                        }
                    }
                });
            widgets::hint(ui, "Type a new group in the side panel.");
        });
        let copy = widgets::menu_item(ui, item("Copy", Icon::Copy, some).submenu());
        SubMenu::new().show(ui, &copy, |ui| {
            ui.set_width(180.0);
            for (what, text, end) in [
                (Copy::Username, "Username", "Ctrl C"),
                (Copy::UserId, "User ID", ""),
                (Copy::ProfileLink, "Profile link", ""),
            ] {
                let entry = Item::new(text).icon(Icon::Copy).end(end);
                if widgets::menu_item(ui, entry).clicked() {
                    self.copy(ui.ctx(), what);
                }
            }
            if widgets::menu_item(ui, Item::new("Launch link").icon(Icon::Copy)).clicked() {
                self.copy_launch_link(ui.ctx());
            }
            ui.separator();
            for (kind, text) in [
                (SecretKind::Password, "Password\u{2026}"),
                (SecretKind::Cookie, "Session cookie\u{2026}"),
            ] {
                let entry = Item::new(text).icon(Icon::Lock).enabled(one.is_some());
                if widgets::menu_item(ui, entry).clicked()
                    && let Some(id) = one
                {
                    self.dialog = Some(Dialog::Secret(id, kind));
                }
            }
        });
        ui.separator();
        let remove = item("Remove\u{2026}", Icon::Trash, some)
            .end("Del")
            .danger();
        if widgets::menu_item(ui, remove).clicked() {
            self.ask_remove();
        }
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let Some(id) = app.shown_in_panel() else {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| widgets::hint(ui, "Select an account to see it here."));
        return;
    };
    let Some(account) = app.account(id).cloned() else {
        return;
    };
    let area = ui.max_rect();
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let inside = egui::Frame::new().inner_margin(egui::Margin {
            left: 16,
            right: 16,
            top: 14,
            bottom: 0,
        });
        inside.show(ui, |ui| header(app, ui, id, &account));
        let p = widgets::palette(ui);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            widgets::tabs(
                ui,
                &mut app.panel_tab,
                &[
                    (PanelTab::Details, "Details"),
                    (PanelTab::Rules, "Launch rules"),
                ],
            );
        });
        ui.add_space(-8.0);
        widgets::rule(ui);

        let changed = app.draft.as_ref().is_some_and(Draft::is_changed);
        // As high as the launch bar beside it, so their lines and buttons meet.
        let foot = area.with_min_y(area.bottom() - theme::LAUNCH_BAR);
        let margin = (theme::LAUNCH_BAR - theme::CONTROL) / 2.0;
        let edits = if changed { theme::LAUNCH_BAR } else { 0.0 };
        let height = (ui.available_height() - foot.height() - edits).max(40.0);
        egui::ScrollArea::vertical()
            .id_salt(("panel", id))
            .auto_shrink(false)
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(16, 4))
                    .show(ui, |ui| body(app, ui, id, &account));
            });
        let line = |ui: &Ui, top: f32| {
            ui.painter()
                .hline(area.x_range(), top + 0.5, (1.0, p.border));
        };
        if changed {
            let row = foot.translate(vec2(0.0, -edits));
            line(ui, row.top());
            // `footer` leaves 4 points above its buttons.
            let inner = row.shrink2(vec2(16.0, margin)).translate(vec2(0.0, -4.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                let answers = widgets::footer(
                    ui,
                    &[Button::new("Save (Ctrl+S)").primary()],
                    &[Button::new("Undo changes")],
                );
                if answers[0].clicked() {
                    app.save_draft();
                }
                if answers[1].clicked() {
                    app.draft = app.account(id).map(Draft::new);
                }
            });
        }
        line(ui, foot.top());
        let builder = egui::UiBuilder::new()
            .max_rect(foot.shrink2(vec2(16.0, margin)))
            .layout(egui::Layout::right_to_left(egui::Align::Center));
        ui.scope_builder(builder, |ui| {
            if ui.add(Button::new("Remove").danger()).clicked() {
                app.ask_remove();
            }
        });
    });
}

fn header(app: &mut App, ui: &mut Ui, id: AccountId, account: &Account) {
    let p = widgets::palette(ui);
    let hide = app.settings.general.hide_usernames;
    let at = app
        .accounts
        .iter()
        .position(|a| a.id == id)
        .unwrap_or_default();
    let name = shown_name(account, hide, at + 1);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let (face, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        widgets::face(
            ui,
            face,
            app.face(account.user_id),
            &name,
            app.is_offline(at),
            egui::CornerRadius::same(7),
        );
        let room = (ui.available_width() - theme::CONTROL - 10.0).max(40.0);
        let (text, _) = ui.allocate_exact_size(vec2(room, 40.0), Sense::hover());
        let second = if hide || name == account.username {
            String::new()
        } else {
            account.username.clone()
        };
        let first_y = if second.is_empty() { 20.0 } else { 11.0 };
        widgets::line(
            ui.painter(),
            text.left_top() + vec2(0.0, first_y),
            Align2::LEFT_CENTER,
            room,
            &name,
            Type::Page,
            p.text,
        );
        widgets::line(
            ui.painter(),
            text.left_top() + vec2(0.0, 30.0),
            Align2::LEFT_CENTER,
            room,
            &second,
            Type::Body,
            p.text3,
        );
        let more = ui.add(Button::only(Icon::More, "More actions"));
        egui::Popup::menu(&more).show(|ui| app.account_menu(ui));
    });
    let count = app.selection.len();
    let words = if count > 1 {
        format!("First of {count} accounts selected")
    } else {
        "1 selected".to_owned()
    };
    widgets::hint(ui, &words);
    let one = app.selection.only().is_some();
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        let quick = Button::new("Quick Log In")
            .icon(Icon::Key)
            .width(width)
            .enabled(one);
        if ui.add(quick).clicked() {
            app.open_quick_login(id);
        }
        let open = Button::new("Open browser")
            .icon(Icon::External)
            .width(width)
            .enabled(one);
        if ui.add(open).clicked() {
            app.open_browser(id, browser::HOME);
        }
    });
}

fn body(app: &mut App, ui: &mut Ui, id: AccountId, account: &Account) {
    let hide = app.settings.general.hide_usernames;
    let focus = app.focus_alias || (app.zone == Zone::Panel && std::mem::take(&mut app.focus_zone));
    app.focus_alias = false;
    let tab = app.panel_tab;
    let sign_in = app.sign_in(id);
    let groups = app.all_groups();
    let monitors = app.monitors.clone();
    let mut check = false;
    let mut renew = None;
    let Some(draft) = &mut app.draft else {
        return;
    };
    if draft.id != id {
        return;
    }
    let mut form = Form {
        id,
        hidden: hide.then_some(account),
        values: &mut draft.now,
        member_of: account.groups().map(str::to_owned).collect(),
        membership: None,
    };
    match tab {
        PanelTab::Details => {
            form.about(ui, focus, &groups, &mut app.new_group);
            section(ui, "Session");
            form_row(ui, "Sign-in", LABEL, |ui, _| {
                // The button first: long words are cut instead of pushing it,
                // and with it the panel, out of its width.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    check = ui.add(Button::only(Icon::Refresh, "Check")).clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        sign_in.show(ui);
                    });
                });
            });
            renew = account_state::facts(ui, account, LABEL);
            if !hide {
                if let Some(display) = &account.display_name {
                    fact(ui, "Display name", display);
                }
                fact(ui, "User ID", &account.user_id.to_string());
            }
            let now = time::OffsetDateTime::now_utc();
            fact(ui, "Last used", &last_used_text(account, now));
            section(ui, "Launching");
            form.launching(ui, &monitors);
        }
        PanelTab::Rules => form.rules(ui),
    }
    let membership = form.membership.take();
    if let Err(why) = draft.edit() {
        widgets::remark(ui, Icon::Error, widgets::Tone::Error, &why);
    }
    if check {
        app.check_health(vec![id]);
    }
    if let Some(on) = renew {
        app.set_auto_refresh(id, on);
    }
    if let Some((group, member)) = membership {
        // A group being typed for the list heading counts first.
        app.save_draft();
        app.set_members(&group, vec![id], member);
    }
}

fn section(ui: &mut Ui, name: &str) {
    ui.add_space(6.0);
    ui.label(Type::Strong.text(name));
}

fn fact(ui: &mut Ui, name: &str, value: &str) {
    form_row(ui, name, LABEL, |ui, label| {
        ui.label(value).labelled_by(label);
    });
}

struct Form<'a> {
    id: AccountId,
    /// Set in hide-usernames mode, to mask text that would show its names.
    hidden: Option<&'a Account>,
    values: &'a mut Values,
    /// Every group the account is in, the one it is listed under first.
    member_of: Vec<String>,
    /// A group to join or to leave.
    membership: Option<(String, bool)>,
}

fn one_line<'t>(
    text: &'t mut String,
    salt: impl std::hash::Hash + std::fmt::Debug,
    secret: bool,
) -> egui::TextEdit<'t> {
    egui::TextEdit::singleline(text)
        .id_salt(salt)
        .password(secret)
        .desired_width(f32::INFINITY)
}

impl Form<'_> {
    /// The groups it is in besides the one it is listed under.
    fn other_groups(&mut self, ui: &mut Ui, groups: &[String]) {
        let listed = self.member_of.first().cloned().unwrap_or_default();
        form_row(ui, "Also in", LABEL, |ui, _| {
            ui.vertical(|ui| {
                for group in self.member_of.iter().skip(1) {
                    let name = if self.mask(group) {
                        "Hidden".to_owned()
                    } else {
                        GroupKey::parse(group).name
                    };
                    ui.horizontal(|ui| {
                        let spoken = format!("Remove from group {name}");
                        if ui.add(Button::only(Icon::Close, &spoken)).clicked() {
                            self.membership = Some((group.clone(), false));
                        }
                        ui.add(egui::Label::new(&name).truncate());
                    });
                }
                let width = Some(ui.available_width());
                widgets::select(ui, "Add to group", "Add to group\u{2026}", width, |ui| {
                    let others = groups.iter().filter(|g| !self.member_of.contains(g));
                    let mut any = false;
                    for group in others.filter(|g| **g != listed) {
                        any = true;
                        let name = GroupKey::parse(group).name;
                        if widgets::menu_item(ui, Item::new(&name)).clicked() {
                            self.membership = Some((group.clone(), true));
                        }
                    }
                    if !any {
                        widgets::hint(ui, "Make more groups on the Groups page.");
                    }
                });
            });
        });
    }

    fn mask(&self, text: &str) -> bool {
        self.hidden.is_some_and(|account| gives_away(account, text))
    }

    fn about(&mut self, ui: &mut Ui, focus_alias: bool, groups: &[String], new_group: &mut bool) {
        let id = self.id;
        let secret = self.mask(&self.values.alias);
        form_row(ui, "Alias", LABEL, |ui, label| {
            let edit =
                one_line(&mut self.values.alias, ("alias", id), secret).char_limit(MAX_ALIAS_CHARS);
            let alias = widgets::field(ui, edit).labelled_by(label);
            if focus_alias {
                alias.request_focus();
            }
        });
        let secret = self.mask(&self.values.group);
        form_row(ui, "Group", LABEL, |ui, label| {
            if *new_group {
                let edit = one_line(&mut self.values.group, ("group", id), secret)
                    .hint_text(DEFAULT_GROUP);
                widgets::field(ui, edit).labelled_by(label).on_hover_text(
                    "Start with a number, such as \u{201c}1 Main\u{201d}, to set the order.",
                );
                return;
            }
            let shown = if secret {
                "Hidden".to_owned()
            } else {
                GroupKey::parse(&self.values.group).name
            };
            let width = Some(ui.available_width());
            widgets::select(ui, "Group", &shown, width, |ui| {
                for group in groups {
                    let name = GroupKey::parse(group).name;
                    if widgets::menu_item(ui, Item::new(&name)).clicked() {
                        self.values.group.clone_from(group);
                    }
                }
                ui.separator();
                if widgets::menu_item(ui, Item::new("New group\u{2026}").icon(Icon::Plus)).clicked()
                {
                    *new_group = true;
                }
            });
        });
        self.other_groups(ui, groups);

        let colour = widgets::palette(ui).text3;
        let count = self.values.description.chars().count();
        let label = ui.label(
            Type::Body
                .text(format!("Description ({count}/{MAX_DESCRIPTION_CHARS})"))
                .color(colour),
        );
        let secret = self.mask(&self.values.description);
        let edit = egui::TextEdit::multiline(&mut self.values.description)
            .password(secret)
            .id_salt(("description", id))
            .char_limit(MAX_DESCRIPTION_CHARS)
            .desired_rows(3)
            .desired_width(f32::INFINITY);
        widgets::field(ui, edit).labelled_by(label.id);

        ui.horizontal(|ui| {
            ui.label(Type::Strong.text("Custom fields"));
            ui.add_space((ui.available_width() - theme::CONTROL).max(0.0));
            if ui.add(Button::only(Icon::Plus, "Add field")).clicked() {
                self.values.fields.push((String::new(), String::new()));
            }
        });
        let hidden = self.hidden;
        let mask = |text: &str| hidden.is_some_and(|account| gives_away(account, text));
        let mut removed = None;
        for (at, (name, value)) in self.values.fields.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let secret = mask(name);
                let edit = one_line(name, ("field name", id, at), secret)
                    .hint_text("Name")
                    .desired_width(LABEL - 22.0);
                widgets::field(ui, edit);
                let secret = mask(value);
                let edit = one_line(value, ("field value", id, at), secret)
                    .hint_text("Value")
                    .desired_width(ui.available_width() - theme::CONTROL - 24.0);
                widgets::field(ui, edit);
                if ui.add(Button::only(Icon::Close, "Remove field")).clicked() {
                    removed = Some(at);
                }
            });
        }
        if let Some(at) = removed {
            self.values.fields.remove(at);
        }
    }

    fn launching(&mut self, ui: &mut Ui, monitors: &[WindowRect]) {
        let id = self.id;
        let values = &mut *self.values;
        form_row(ui, "Saved game", LABEL, |ui, label| {
            let edit =
                one_line(&mut values.game, ("game", id), false).hint_text("Place ID or link");
            widgets::field(ui, edit).labelled_by(label);
        });
        form_row(ui, "Server", LABEL, |ui, label| {
            let secret =
                !values.server.is_empty() && uuid::Uuid::parse_str(&values.server).is_err();
            let edit = one_line(&mut values.server, ("server", id), secret).hint_text("Any server");
            widgets::field(ui, edit).labelled_by(label);
        });
        form_row(ui, "Window", LABEL, |ui, _| {
            let places = places(monitors);
            let shown = match values.window {
                None => "Where Roblox puts it".to_owned(),
                Some(window) => places.iter().find(|p| p.1 == window).map_or_else(
                    || format!("{} by {}", window.width, window.height),
                    |p| p.0.clone(),
                ),
            };
            let width = Some(ui.available_width());
            widgets::select(ui, "Window", &shown, width, |ui| {
                if widgets::menu_item(ui, Item::new("Where Roblox puts it")).clicked() {
                    values.window = None;
                }
                for (name, rect) in &places {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        values.window = Some(*rect);
                    }
                }
            });
        });
        form_row(ui, "FPS cap", LABEL, |ui, label| {
            let edit = one_line(&mut values.fps_cap, ("fps", id), false)
                .hint_text("Same as settings")
                .char_limit(5);
            widgets::field(ui, edit).labelled_by(label);
        });
        form_row(ui, "Priority", LABEL, |ui, _| {
            let current = PRIORITIES
                .iter()
                .find(|p| p.0 == values.priority)
                .map_or("", |p| p.1);
            let width = Some(ui.available_width());
            widgets::select(ui, "Process priority", current, width, |ui| {
                for (priority, name) in PRIORITIES {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        values.priority = priority;
                    }
                }
            });
        });
        form_row(ui, "Processors", LABEL, |ui, label| {
            let edit = one_line(&mut values.cpu_limit, ("cpus", id), false)
                .hint_text("As in settings")
                .char_limit(3);
            widgets::field(ui, edit)
                .labelled_by(label)
                .on_hover_text("How many this client may use. 0 for all.");
        });
        form_row(ui, "Sound", LABEL, |ui, _| {
            let current = SOUNDS
                .iter()
                .find(|s| s.0 == values.mute)
                .map_or("", |s| s.1);
            let width = Some(ui.available_width());
            widgets::select(ui, "Client sound", current, width, |ui| {
                for (mute, name) in SOUNDS {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        values.mute = mute;
                    }
                }
            });
        });
    }

    fn rules(&mut self, ui: &mut Ui) {
        let id = self.id;
        let rules = &mut self.values.rules;
        form_row(ui, "Relaunch", LABEL, |ui, _| {
            widgets::switch(ui, &mut rules.enabled, "Relaunch after a disconnect");
            ui.label("After a disconnect");
        });
        form_row(ui, "Group rules", LABEL, |ui, _| {
            widgets::switch(
                ui,
                &mut self.values.follow_group_relaunch,
                "Follow the rejoin rules of the account's group",
            );
            ui.label("Follow the group");
        });
        widgets::hint(
            ui,
            "When the group has rejoin rules on and this follows the group, the group's rules are used instead of these.",
        );
        for (name, value, hint, salt) in [
            ("Attempts", &mut rules.attempts, "5", "attempts"),
            ("Wait (s)", &mut rules.cooldown_secs, "60", "cooldown"),
            ("Reset (min)", &mut rules.reset_mins, "10", "reset"),
            ("Quiet from", &mut rules.quiet_from, "23:00", "quiet from"),
            (
                "Quiet until",
                &mut rules.quiet_until,
                "07:00",
                "quiet until",
            ),
        ] {
            form_row(ui, name, LABEL, |ui, label| {
                let edit = one_line(value, (salt, id), false).hint_text(hint);
                widgets::field(ui, edit).labelled_by(label);
            });
        }
        widgets::hint(
            ui,
            "Attempts are forgotten after the reset time connected. No relaunches in the quiet hours.",
        );
        let restart = &mut self.values.restart;
        form_row(ui, "Restart", LABEL, |ui, _| {
            let current = RESTARTS
                .iter()
                .find(|r| r.0 == *restart)
                .map_or("", |r| r.1);
            let width = Some(ui.available_width());
            widgets::select(ui, "Timed restart", current, width, |ui| {
                for (mode, name) in RESTARTS {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        *restart = mode;
                    }
                }
            });
        });
        if *restart == RestartMode::Hours {
            let hours = &mut self.values.restart_hours;
            form_row(ui, "Every (h)", LABEL, |ui, label| {
                let edit = one_line(hours, ("restart", id), false).hint_text("6");
                widgets::field(ui, edit).labelled_by(label);
            });
        }
        widgets::hint(
            ui,
            "Closes the client on time and joins the same game again, with or without relaunching.",
        );
        section(ui, "Leave this account out");
        let watch = &mut self.values.watch;
        for (name, words, value) in [
            (
                "Rules",
                "Never close it by the watcher's rules",
                &mut watch.skip_rules,
            ),
            (
                "Memory",
                "Never read its client's memory",
                &mut watch.skip_memory_scan,
            ),
        ] {
            form_row(ui, name, LABEL, |ui, _| {
                widgets::switch(ui, value, words);
                ui.add(egui::Label::new(words).wrap());
            });
        }
    }
}

const RESTARTS: [(RestartMode, &str); 3] = [
    (RestartMode::Global, "As in settings"),
    (RestartMode::Off, "Never"),
    (RestartMode::Hours, "Every so often"),
];

const SOUNDS: [(Option<bool>, &str); 3] = [
    (None, "As in settings"),
    (Some(true), "Muted"),
    (Some(false), "Not muted"),
];

const PRIORITIES: [(ProcessPriority, &str); 4] = [
    (ProcessPriority::Low, "Low"),
    (ProcessPriority::BelowNormal, "Below normal"),
    (ProcessPriority::Normal, "Normal"),
    (ProcessPriority::AboveNormal, "Above normal"),
];

/// The window places offered for each monitor.
fn places(monitors: &[WindowRect]) -> Vec<(String, WindowRect)> {
    let mut places = Vec::new();
    for (at, &work) in monitors.iter().enumerate() {
        let n = at + 1;
        let half = work.width / 2;
        let left = WindowRect {
            width: half,
            ..work
        };
        let right = WindowRect {
            x: work.x.saturating_add_unsigned(half),
            ..left
        };
        places.push((format!("Monitor {n}, whole"), work));
        places.push((format!("Monitor {n}, left"), left));
        places.push((format!("Monitor {n}, right"), right));
    }
    places
}
