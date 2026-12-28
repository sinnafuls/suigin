//! Place lists, the timed switch and finished accounts. Also the pieces other
//! screens show for them: the completion webhook and the join code question.

use std::sync::Arc;

use eframe::egui::{self, Ui};
use ram_core::account::{GroupKey, JoinTarget};
use ram_core::schedule::{ListOwner, PlaceList, Schedules};
use ram_core::{AccountId, ApiError, Explain, Explanation, SecretString, StateKind};
use ram_engine::EngineError;

use crate::account_list::group_names;
use crate::app::App;
use crate::background::update;
use crate::dialog::{Dialog, Risk};
use crate::icons::Icon;
use crate::launch::game_target;
use crate::theme;
use crate::view::goals::GoalForm;
use crate::view::{PageDef, forget};
use crate::widgets::{self, Button, Item, section, setting_row, switch};

pub(super) const PAGE: PageDef = PageDef {
    title: "Schedules",
    icon: Icon::Clock,
    foot: false,
    count: |_| None,
    actions: |_, _| {},
    keys: |_, _| {},
    show,
};

#[derive(Default)]
pub(crate) struct SchedulePage {
    /// As saved.
    pub data: Schedules,
    /// Whose list is shown.
    pub owner: Option<ListOwner>,
    /// Places being pasted in.
    pub paste: String,
    pub skipped: Option<String>,
    /// Hours being typed or dragged, not saved yet.
    hours: Option<(String, u32)>,
    pub has_webhook: bool,
    /// The completion webhook address being typed.
    pub webhook: String,
    pub webhook_error: Option<Explanation>,
    pub goals: GoalForm,
}

type Run = Box<dyn FnOnce(&mut App)>;

pub(crate) enum ScheduleDialog {
    RemoveFinished(Vec<AccountId>),
    RenewCode {
        account: AccountId,
        server: u64,
        name: String,
    },
    RestartHost(std::path::PathBuf),
}

/// The places in pasted text, and a sentence about the entries left out. The
/// entries are numbered and not quoted: a private server link is a secret.
pub(crate) fn places_in(text: &str) -> (Vec<JoinTarget>, Option<String>) {
    let entries = text
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|entry| !entry.is_empty());
    let (mut places, mut bad) = (Vec::new(), Vec::new());
    for (at, entry) in entries.enumerate() {
        let private = entry.contains("privateServerLinkCode");
        let (game, server) = if private { ("", entry) } else { (entry, "") };
        match game_target(game, server) {
            Ok(Some(target)) => places.push(target),
            _ => bad.push((at + 1).to_string()),
        }
    }
    let skipped = match bad.as_slice() {
        [] => None,
        [one] => Some(format!(
            "Entry {one} was skipped. It is not a place ID or a game link."
        )),
        many => Some(format!(
            "Entries {} were skipped. They are not place IDs or game links.",
            many.join(", ")
        )),
    };
    (places, skipped)
}

fn skipped_entries(bad: &[usize]) -> Option<String> {
    let numbers: Vec<_> = bad.iter().take(20).map(ToString::to_string).collect();
    match bad {
        [] => None,
        [one] => Some(format!(
            "Entry {one} of the file was skipped. It is not a place."
        )),
        _ => Some(format!(
            "Entries of the file skipped: {}. The first: {}.",
            bad.len(),
            numbers.join(", ")
        )),
    }
}

pub(super) fn group_label(group: &str) -> String {
    let name = GroupKey::parse(group).name;
    if name.is_empty() {
        "No group".to_owned()
    } else {
        name
    }
}

impl App {
    pub(crate) fn load_schedules(&mut self) {
        self.schedule.data = self.engine.schedules().unwrap_or_default();
        self.schedule.has_webhook = self.engine.has_completion_webhook().unwrap_or(false);
        self.schedule.goals.has_endpoint = self.engine.has_condition_endpoint().unwrap_or(false);
    }

    pub(super) fn owner_label(&self, owner: &ListOwner) -> String {
        match owner {
            ListOwner::Account(id) => self.name_of(*id),
            ListOwner::Group(group) => format!("Group {}", group_label(group)),
            ListOwner::Global => "All accounts".to_owned(),
        }
    }

    /// A refusal is a plain sentence, without advice about correcting a value.
    fn schedule_refused(&mut self, error: &EngineError) {
        match error {
            EngineError::Api(ApiError::InvalidInput(why)) => self.warn(*why, ""),
            error => self.report(error),
        }
    }

    pub(crate) fn start_list(&mut self, owner: ListOwner) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let started = engine.start_list(&owner);
            update(move |app| match started {
                Ok(account) => {
                    let name = app.name_of(account);
                    app.info(format!("{name} is in the launch queue."));
                }
                Err(error) => app.schedule_refused(&error),
            })
        });
    }

    pub(crate) fn switch_now(&mut self, group: String) {
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let switched = engine.switch_now(&group).await;
            update(move |app| {
                match switched {
                    Ok(account) => {
                        let name = app.name_of(account);
                        app.info(format!("Switching to {name}."));
                    }
                    Err(error) => app.schedule_refused(&error),
                }
                app.refetch();
            })
        });
    }

    pub(crate) fn import_places(&mut self, owner: ListOwner) {
        let Some(pick) = self.services.pick_places.clone() else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            let read = match picked {
                Ok(Some(file)) => Some(engine.import_places(&owner, &file).await),
                _ => None,
            };
            update(move |app| match read {
                None => {}
                Some(Ok(read)) => {
                    app.schedule.skipped = skipped_entries(&read.bad);
                    app.info(format!("Places added: {}.", read.added));
                    app.refetch();
                }
                Some(Err(error)) => app.schedule_refused(&error),
            })
        });
    }

    pub(crate) fn export_places(&mut self, owner: ListOwner) {
        let Some(pick) = self.services.save_places.clone() else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            let written = match picked {
                Ok(Some(file)) => Some(engine.export_places(&owner, &file).await),
                _ => None,
            };
            update(move |app| match written {
                None => {}
                Some(Ok(0)) => app.info("The place list was saved."),
                Some(Ok(private)) => app.info(format!(
                    "The place list was saved without its private servers: {private}."
                )),
                Some(Err(error)) => app.schedule_refused(&error),
            })
        });
    }

    /// Adds the pasted places. Entries that are not places stay out.
    pub(crate) fn add_pasted_places(&mut self, owner: ListOwner) {
        let (places, skipped) = places_in(&self.schedule.paste);
        self.schedule.skipped = skipped;
        if places.is_empty() {
            return;
        }
        self.schedule.paste.clear();
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.add_places(&owner, places).await });
    }

    pub(crate) fn ask_remove_finished(&mut self) {
        let done = self.accounts.iter();
        let done = done.filter(|a| a.state.kind == StateKind::Done);
        let ids: Vec<_> = done.map(|a| a.id).collect();
        if !ids.is_empty() {
            self.dialog = Some(Dialog::Schedule(ScheduleDialog::RemoveFinished(ids)));
        }
    }

    /// The browser profiles go only once the accounts did.
    pub(crate) fn remove_finished(&mut self, ids: Vec<AccountId>) {
        self.draft = None;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let removed = engine.remove_finished(&ids).await;
            // Not from the result: a failed save has still removed them.
            let gone = engine.gone(&ids);
            update(move |app| {
                app.discard_browsers(&gone);
                app.saved(removed);
                app.refetch();
            })
        });
    }

    pub(crate) fn renew_join_code(&mut self, account: AccountId, server: u64) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let renewed = engine.renew_join_code(account, server).await;
            update(move |app| match renewed {
                Ok(link) => {
                    app.reload_private_servers();
                    app.info("The join code was renewed. Old links no longer work.");
                    if let Some(link) = link {
                        app.hold_secret(link);
                    }
                }
                Err(error) => app.report(&error),
            })
        });
    }

    fn save_completion_webhook(&mut self, url: Option<SecretString>) {
        self.schedule.webhook_error = None;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.set_completion_webhook(url).await;
            update(move |app| {
                match done {
                    Err(error @ EngineError::Api(_)) => {
                        app.schedule.webhook_error = Some(error.explain());
                    }
                    done => {
                        if app.saved(done).is_some() {
                            app.schedule.webhook.clear();
                        }
                    }
                }
                app.load_schedules();
            })
        });
    }

    /// Sends a test to a saved webhook. The address stays in the engine.
    pub(crate) fn test_saved_webhook(&mut self, completion: bool) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let sent = if completion {
                engine.test_completion_webhook().await
            } else {
                engine.test_discord_webhook().await
            };
            update(move |app| match sent {
                Ok(true) => app.info("The test message was sent."),
                Ok(false) => app.warn(
                    "The test message could not be sent.",
                    "Check the address and your internet connection.",
                ),
                Err(error) => app.report(&error),
            })
        });
    }
}

fn show(app: &mut App, ui: &mut Ui) {
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Frame::new().inner_margin(16).show(ui, |ui| {
                ui.set_width(ui.available_width().min(720.0));
                if app.accounts.is_empty() {
                    widgets::text(ui, "Add an account to set up schedules.");
                    return;
                }
                switches(app, ui);
                lists(app, ui);
                super::goals::show(app, ui);
                finished(app, ui);
            });
        });
}

fn switches(app: &mut App, ui: &mut Ui) {
    let mut set = None;
    let mut now = None;
    section(ui, "Timed switch", |ui| {
        for group in group_names(&app.accounts) {
            let saved = app.schedule.data.switch(&group).cloned();
            let saved = saved.unwrap_or_default();
            let title = format!("Group {}", group_label(&group));
            let about = saved.stopped.as_ref().map_or_else(
                || String::from("Closes the running client and starts the next account."),
                |why| format!("Stopped. {why}"),
            );
            setting_row(ui, &title, &about, |ui, label| {
                let name = format!("Switch now in {title}");
                if ui.add(Button::new("Switch now").name(&name)).clicked() {
                    now = Some(group.clone());
                }
                let typed = app.schedule.hours.as_ref();
                let typed = typed.filter(|(of, _)| *of == group).map(|(_, h)| *h);
                let mut hours = typed.unwrap_or(saved.hours);
                let field = egui::DragValue::new(&mut hours)
                    .range(1..=168)
                    .prefix("every ")
                    .suffix(" h");
                // Saved once the edit ends: every save makes a backup.
                let field = ui.add(field).labelled_by(label);
                if field.dragged() || field.has_focus() {
                    if field.changed() {
                        app.schedule.hours = Some((group.clone(), hours));
                    }
                } else if typed.is_some() || field.changed() {
                    app.schedule.hours = None;
                    if hours != saved.hours {
                        set = Some((group.clone(), saved.enabled, hours));
                    }
                }
                let mut on = saved.enabled;
                let name = format!("Timed switch of {title}");
                if switch(ui, &mut on, &name).changed() {
                    set = Some((group.clone(), on, hours));
                }
            });
        }
    });
    widgets::hint(
        ui,
        "It never starts after a ban, a restriction, a failed launch or a security check: \
         the group\u{2019}s switch turns off and tells you.",
    );
    if let Some((group, on, hours)) = set {
        let engine = Arc::clone(&app.engine);
        app.change(async move { engine.set_group_switch(&group, on, hours).await });
    }
    if let Some(group) = now {
        app.switch_now(group);
    }
}

enum Edit {
    Done(usize, bool),
    Remove(usize),
    Skip,
    Wrap(bool),
    Add(JoinTarget),
}

fn lists(app: &mut App, ui: &mut Ui) {
    let groups = group_names(&app.accounts);
    let known = |owner: &ListOwner| match owner {
        ListOwner::Account(id) => app.account(*id).is_some(),
        ListOwner::Group(group) => groups.contains(group),
        ListOwner::Global => !app.accounts.is_empty(),
    };
    if !app.schedule.owner.as_ref().is_some_and(known) {
        let first = match app.shown_in_panel() {
            Some(id) => Some(ListOwner::Account(id)),
            None => groups.first().cloned().map(ListOwner::Group),
        };
        app.schedule.owner = first;
    }
    let Some(owner) = app.schedule.owner.clone() else {
        return;
    };
    let list = app.schedule.data.list(&owner).cloned();
    let list = list.unwrap_or_else(|| PlaceList::new(owner.clone()));

    let mut chosen = None;
    let mut edit = None;
    let mut start = false;
    let mut import_from = false;
    let mut export_to = false;
    section(ui, "Place list", |ui| {
        let about = match owner {
            ListOwner::Global => "Used when the account and its group have no list.",
            _ => "",
        };
        setting_row(ui, "List for", about, |ui, _| {
            let current = app.owner_label(&owner);
            widgets::select(ui, "List for", &current, None, |ui| {
                let groups = groups.iter().cloned().map(ListOwner::Group);
                let accounts = app.accounts.iter().map(|a| ListOwner::Account(a.id));
                for other in groups.chain(accounts).chain([ListOwner::Global]) {
                    if widgets::menu_item(ui, Item::new(&app.owner_label(&other))).clicked() {
                        chosen = Some(other);
                        ui.close();
                    }
                }
            });
        });
        let current = list.current().ok();
        for (at, place) in list.places.iter().enumerate() {
            let title = format!("{}. {}", at + 1, app.target_label(&place.target));
            let about = match (place.done, current == Some(at)) {
                (true, _) => "Done",
                (false, true) => "Next to start",
                (false, false) => "",
            };
            ui.push_id(at, |ui| {
                setting_row(ui, &title, about, |ui, _| {
                    let (words, name) = if place.done {
                        ("Not done", format!("Mark place {} as not done", at + 1))
                    } else {
                        ("Done", format!("Mark place {} as done", at + 1))
                    };
                    if ui.add(Button::new(words).name(&name)).clicked() {
                        edit = Some(Edit::Done(at, !place.done));
                    }
                    let name = format!("Remove place {} from the list", at + 1);
                    let remove = Button::new("").name(&name).icon(Icon::Trash);
                    if ui.add(remove).clicked() {
                        edit = Some(Edit::Remove(at));
                    }
                });
            });
        }
        let about = if list.places.is_empty() {
            "No places yet."
        } else if current.is_some() {
            ""
        } else if list.places.iter().all(|p| p.done) {
            "Every place is done."
        } else {
            "The end of the list is reached."
        };
        setting_row(ui, "Start from the list", about, |ui, _| {
            let skip = Button::new("Skip to the next").enabled(current.is_some());
            if ui.add(skip).clicked() {
                edit = Some(Edit::Skip);
            }
            start = ui.add(Button::new("Start").primary()).clicked();
        });
        let about = "Private servers are not written to a file.";
        setting_row(ui, "File", about, |ui, _| {
            let export = Button::new("Export").name("Export the place list");
            if ui.add(export.enabled(!list.places.is_empty())).clicked() {
                export_to = true;
            }
            let import = Button::new("Import").name("Import a place list");
            import_from = ui.add(import).clicked();
        });
        let title = "Start again from the top at the end";
        setting_row(ui, title, "", |ui, _| {
            let mut wrap = list.wrap;
            if switch(ui, &mut wrap, title).changed() {
                edit = Some(Edit::Wrap(wrap));
            }
        });
    });

    let id = ui.make_persistent_id("places to add");
    let field = egui::TextEdit::multiline(&mut app.schedule.paste)
        .id(id)
        .desired_rows(2)
        .hint_text("Place IDs or game links")
        .desired_width(ui.available_width() - 18.0);
    widgets::labelled(ui, "Add places", field);
    let mut add = false;
    ui.horizontal(|ui| {
        let typed = !app.schedule.paste.trim().is_empty();
        add = ui.add(Button::new("Add").enabled(typed)).clicked();
        let favourites: Vec<_> = app
            .favourites
            .iter()
            .filter(|f| !matches!(f.target, JoinTarget::FollowUser { .. }))
            .collect();
        if !favourites.is_empty() {
            widgets::select(ui, "Add a favourite", "Add a favourite", None, |ui| {
                for favourite in favourites {
                    if widgets::menu_item(ui, Item::new(&favourite.name)).clicked() {
                        edit = Some(Edit::Add(favourite.target.clone()));
                        ui.close();
                    }
                }
            });
        }
    });
    if let Some(skipped) = &app.schedule.skipped {
        widgets::hint(ui, skipped);
    }
    ui.add_space(theme::CONTROL / 2.0);

    if let Some(chosen) = chosen {
        app.schedule.owner = Some(chosen);
        app.schedule.paste.clear();
        app.schedule.skipped = None;
        forget(ui.ctx(), id);
        return;
    }
    if add {
        app.add_pasted_places(owner.clone());
    }
    if start {
        app.start_list(owner.clone());
    }
    if import_from {
        app.import_places(owner.clone());
    }
    if export_to {
        app.export_places(owner.clone());
    }
    if let Some(edit) = edit {
        let engine = Arc::clone(&app.engine);
        app.change(async move {
            match edit {
                Edit::Done(at, done) => engine.set_place_done(&owner, at, done).await,
                Edit::Remove(at) => engine.remove_place(&owner, at).await,
                Edit::Skip => engine.skip_place(&owner).await,
                Edit::Wrap(wrap) => engine.set_list_wrap(&owner, wrap).await,
                Edit::Add(target) => engine.add_places(&owner, vec![target]).await,
            }
        });
    }
}

fn finished(app: &mut App, ui: &mut Ui) {
    let done = app.accounts.iter();
    let count = done.filter(|a| a.state.kind == StateKind::Done).count();
    let mut ask = false;
    let mut auto = app.editing.general.remove_finished;
    let mut turned = false;
    section(ui, "Finished accounts", |ui| {
        let about = match count {
            0 => "No account is marked as done.".to_owned(),
            1 => "1 account is marked as done.".to_owned(),
            n => format!("{n} accounts are marked as done."),
        };
        setting_row(ui, "Accounts marked as done", &about, |ui, _| {
            let remove = Button::new("Remove finished accounts\u{2026}").enabled(count > 0);
            ask = ui.add(remove).clicked();
        });
        let title = "Remove them by itself";
        let about = "After their clients close and a backup is made.";
        setting_row(ui, title, about, |ui, _| {
            turned = switch(ui, &mut auto, title).changed();
        });
    });
    if turned {
        app.toggle_risky(Risk::RemoveFinished, auto);
    }
    if ask {
        app.ask_remove_finished();
    }
}

/// The completion webhook on the notification settings. The address is written,
/// never shown.
pub(super) fn webhook_settings(app: &mut App, ui: &mut Ui) {
    let saved = app.schedule.has_webhook;
    let mut test = false;
    let mut remove = false;
    let mut save = false;
    section(ui, "Completion webhook", |ui| {
        let about = if saved {
            "An address is saved. It is not shown again."
        } else {
            "Told when an account is switched or marked as done."
        };
        setting_row(ui, "Saved address", about, |ui, _| {
            let button = Button::new("Send a test").name("Test the completion webhook");
            test = ui.add(button.enabled(saved)).clicked();
            let button = Button::new("Remove").name("Remove the completion webhook");
            remove = saved && ui.add(button).clicked();
        });
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            let id = ui.make_persistent_id("completion webhook");
            let edit = egui::TextEdit::singleline(&mut app.schedule.webhook)
                .id(id)
                .password(true)
                .hint_text("https://\u{2026}")
                .desired_width(ui.available_width() - 18.0);
            let field = widgets::labelled(ui, "Completion webhook address", edit);
            let typed = !app.schedule.webhook.trim().is_empty();
            if !typed && !field.has_focus() {
                forget(ui.ctx(), id);
            }
            if let Some(why) = &app.schedule.webhook_error {
                widgets::hint(ui, &format!("{} {}", why.message, why.next_step));
            }
            let button = Button::new("Save completion webhook").primary();
            save = ui.add(button.enabled(typed)).clicked();
        });
    });
    if save {
        let url = SecretString::from(app.schedule.webhook.trim());
        app.save_completion_webhook(Some(url));
    }
    if remove {
        app.save_completion_webhook(None);
    }
    if test {
        app.test_saved_webhook(true);
    }
}

pub(super) fn dialog(app: &App, ui: &mut Ui, dialog: &mut ScheduleDialog) -> Option<Run> {
    let close = |app: &mut App| app.dialog = None;
    let (title, lines, yes, then): (String, Vec<String>, &str, Run) = match dialog {
        ScheduleDialog::RestartHost(root) => {
            let root = root.clone();
            (
                "Restart the script host?".to_owned(),
                vec![
                    root.display().to_string(),
                    "Its program is ended and started again. Clients it is attached to may close."
                        .to_owned(),
                ],
                "Restart",
                Box::new(move |app: &mut App| {
                    app.dialog = None;
                    app.restart_host(root);
                }),
            )
        }
        ScheduleDialog::RemoveFinished(ids) => {
            let ids = ids.clone();
            let names: Vec<_> = ids.iter().map(|&id| app.name_of(id)).collect();
            (
                "Remove finished accounts?".to_owned(),
                vec![
                    names.join(", "),
                    "Their sign-ins and browser profiles are removed. A backup is made \
                         first; if it fails, nothing is removed."
                        .to_owned(),
                    "The backup made first stays until 50 newer removals have each made one."
                        .to_owned(),
                ],
                "Remove",
                Box::new(move |app: &mut App| {
                    app.dialog = None;
                    app.remove_finished(ids);
                }),
            )
        }
        ScheduleDialog::RenewCode {
            account,
            server,
            name,
        } => {
            let (account, server) = (*account, *server);
            (
                format!("Renew the join code of {name}?"),
                vec![
                    "Links made before stop working.".to_owned(),
                    "The new link is copied when Roblox sends one.".to_owned(),
                ],
                "Renew",
                Box::new(move |app: &mut App| {
                    app.dialog = None;
                    app.renew_join_code(account, server);
                }),
            )
        }
    };
    widgets::dialog_title(ui, &title);
    egui::ScrollArea::vertical()
        .max_height(160.0)
        .show(ui, |ui| {
            for line in &lines {
                widgets::text(ui, line);
            }
        });
    // Cancel first, so that a stray second click never confirms.
    let answers = widgets::footer(ui, &[], &[Button::new("Cancel"), Button::new(yes).danger()]);
    if answers[0].clicked() {
        return Some(Box::new(close));
    }
    answers[1].clicked().then_some(then)
}

#[cfg(test)]
#[path = "schedules_tests.rs"]
mod tests;
