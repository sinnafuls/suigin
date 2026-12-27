//! The side panel and the actions on selected accounts.

use eframe::egui::{self, RichText};
use ram_core::Account;
use ram_core::account::{DEFAULT_GROUP, GroupKey, MAX_ALIAS_CHARS, MAX_DESCRIPTION_CHARS};

use crate::account_list::{gives_away, group_names, last_used_text, profile_link};
use crate::app::App;
use crate::dialog::Dialog;
use crate::draft::Draft;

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

    /// The context menu, also reached from the toolbar.
    pub(crate) fn account_menu(&mut self, ui: &mut egui::Ui) {
        let ids = self.selected();
        let one = self.selection.only();
        let some = !ids.is_empty();
        let button = |ui: &mut egui::Ui, enabled, text: &str| {
            ui.add_enabled(enabled, egui::Button::new(text)).clicked()
        };
        if button(ui, one.is_some(), "Quick Log In\u{2026} (Ctrl+L)")
            && let Some(id) = one
        {
            self.open_quick_login(id);
        }
        if button(ui, one.is_some(), "Edit (F2)") {
            self.focus_alias = true;
        }
        ui.separator();
        if button(ui, some, "Copy username") {
            self.copy(ui.ctx(), Copy::Username);
        }
        if button(ui, some, "Copy user ID") {
            self.copy(ui.ctx(), Copy::UserId);
        }
        if button(ui, some, "Copy profile link") {
            self.copy(ui.ctx(), Copy::ProfileLink);
        }
        ui.separator();
        ui.add_enabled_ui(some, |ui| {
            ui.menu_button("Move to group", |ui| {
                let mut groups = group_names(&self.accounts);
                if !groups.iter().any(|g| g == DEFAULT_GROUP) {
                    groups.push(DEFAULT_GROUP.to_owned());
                }
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for group in groups {
                            if ui.button(GroupKey::parse(&group).name).clicked() {
                                self.move_to_group(ids.clone(), group);
                            }
                        }
                    });
                ui.weak("For a new group, type its name in the side panel.");
            });
        });
        if button(ui, some, "Check sign-in") {
            self.check_health(ids.clone());
        }
        if button(ui, one.is_some(), "Sign in again with a cookie\u{2026}") {
            self.open_cookie(one);
        }
        if button(ui, one.is_some(), "Sign out other sessions\u{2026}")
            && let Some(id) = one
        {
            self.dialog = Some(Dialog::SignOutOthers(id));
        }
        ui.separator();
        if button(
            ui,
            self.accounts.len() > 1,
            "Sort all accounts by name\u{2026}",
        ) {
            self.dialog = Some(Dialog::SortByName);
        }
        if button(ui, some, "Remove\u{2026} (Del)") {
            self.ask_remove();
        }
    }
}

pub(super) fn show(app: &mut App, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            let Some(id) = app.selection.only() else {
                ui.heading(format!("{} accounts selected", app.selection.len()));
                ui.label("Drag them to reorder or regroup, or right-click for more.");
                ui.add_space(6.0);
                app.account_menu(ui);
                return;
            };
            let Some(account) = app.account(id).cloned() else {
                return;
            };
            let hide = app.settings.general.hide_usernames;
            ui.add(egui::Label::new(RichText::new(app.name_of(id)).heading()).wrap());
            if !hide {
                egui::Grid::new("who").num_columns(2).show(ui, |ui| {
                    ui.weak("Username");
                    ui.label(&account.username);
                    ui.end_row();
                    if let Some(display) = &account.display_name {
                        ui.weak("Display name");
                        ui.label(display);
                        ui.end_row();
                    }
                    ui.weak("User ID");
                    ui.label(account.user_id.to_string());
                    ui.end_row();
                });
            }
            ui.weak(format!(
                "Last used: {}",
                last_used_text(&account, time::OffsetDateTime::now_utc())
            ));
            if ui.button("Quick Log In\u{2026}").clicked() {
                app.open_quick_login(id);
            }
            ui.separator();
            let focus = std::mem::take(&mut app.focus_alias);
            if let Some(draft) = &mut app.draft
                && draft.id == id
            {
                fields(ui, draft, focus, hide.then_some(&account));
            }
            let changed = app.draft.as_ref().is_some_and(Draft::is_changed);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(changed, egui::Button::new("Save (Ctrl+S)"))
                    .clicked()
                {
                    app.save_draft();
                }
                if ui
                    .add_enabled(changed, egui::Button::new("Undo changes"))
                    .clicked()
                {
                    app.draft = app.account(id).map(Draft::new);
                }
            });
        });
}

/// `hidden` masks any text that would show that account's names.
fn fields(ui: &mut egui::Ui, draft: &mut Draft, focus_alias: bool, hidden: Option<&Account>) {
    let mask = |text: &str| hidden.is_some_and(|account| gives_away(account, text));
    let values = &mut draft.now;
    let label = ui.label("Alias");
    let secret = mask(&values.alias);
    let alias = ui
        .add(
            egui::TextEdit::singleline(&mut values.alias)
                .id_salt(("alias", draft.id))
                .password(secret)
                .char_limit(MAX_ALIAS_CHARS)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(label.id);
    if focus_alias {
        alias.request_focus();
    }
    let label = ui.label("Group");
    let secret = mask(&values.group);
    ui.add(
        egui::TextEdit::singleline(&mut values.group)
            .password(secret)
            .id_salt(("group", draft.id))
            .hint_text(DEFAULT_GROUP)
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id)
    .on_hover_text("Start with a number, such as \u{201c}1 Main\u{201d}, to set the order.");
    let label = ui.label(format!(
        "Description ({}/{MAX_DESCRIPTION_CHARS})",
        values.description.chars().count()
    ));
    let secret = mask(&values.description);
    ui.add(
        egui::TextEdit::multiline(&mut values.description)
            .password(secret)
            .id_salt(("description", draft.id))
            .char_limit(MAX_DESCRIPTION_CHARS)
            .desired_rows(4)
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id);
    ui.add_space(4.0);
    ui.label("Custom fields");
    let mut removed = None;
    for (at, (name, value)) in values.fields.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let (secret_name, secret_value) = (mask(name), mask(value));
            ui.add(
                egui::TextEdit::singleline(name)
                    .password(secret_name)
                    .id_salt(("field name", draft.id, at))
                    .hint_text("Name")
                    .desired_width(90.0),
            );
            let rest = (ui.available_width() - 74.0).max(60.0);
            ui.add(
                egui::TextEdit::singleline(value)
                    .password(secret_value)
                    .id_salt(("field value", draft.id, at))
                    .hint_text("Value")
                    .desired_width(rest),
            );
            if ui.small_button("Remove").clicked() {
                removed = Some(at);
            }
        });
    }
    if let Some(at) = removed {
        values.fields.remove(at);
    }
    if ui.button("Add field").clicked() {
        values.fields.push((String::new(), String::new()));
    }
}
