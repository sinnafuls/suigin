//! Goals on the Schedules page: when an account counts as finished.

use std::sync::Arc;

use eframe::egui::{self, Ui};
use ram_core::goals::{BLOX_FRUITS, PET_SIMULATOR_99};
use ram_core::schedule::ListOwner;
use ram_core::{Explain, Explanation, SecretString};
use ram_engine::EngineError;

use crate::account_list::group_names;
use crate::app::App;
use crate::background::update;
use crate::view::forget;
use crate::widgets::{self, Button, Item, section, setting_row, switch};

#[derive(Default)]
pub(crate) struct GoalForm {
    /// Whose goal is shown.
    owner: Option<ListOwner>,
    text: String,
    /// The saved text `text` was taken from.
    from: String,
    error: Option<String>,
    pub has_endpoint: bool,
    endpoint: String,
    endpoint_error: Option<Explanation>,
    /// Scrolls the goals into view once.
    pub reveal: bool,
}

impl GoalForm {
    /// Drops what was typed, the secret address first.
    pub fn leave(&mut self) {
        self.endpoint.clear();
        self.endpoint_error = None;
        self.error = None;
        self.from.clear();
        self.text.clear();
    }
}

impl App {
    fn save_goal(&mut self, owner: ListOwner, enabled: bool) {
        let engine = Arc::clone(&self.engine);
        let text = self.schedule.goals.text.clone();
        self.background.write(async move {
            let saved = engine.set_goal(owner, &text, enabled).await;
            update(move |app| {
                if let Some(checked) = app.saved(saved) {
                    let form = &mut app.schedule.goals;
                    form.error = checked.err();
                    if form.error.is_none() {
                        // Shows the text as saved.
                        form.from.clear();
                        form.text.clear();
                    }
                }
                app.refetch();
            })
        });
    }

    fn save_endpoint(&mut self, url: Option<SecretString>) {
        self.schedule.goals.endpoint_error = None;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.set_condition_endpoint(url).await;
            update(move |app| {
                match done {
                    Err(error @ EngineError::Api(_)) => {
                        app.schedule.goals.endpoint_error = Some(error.explain());
                    }
                    done => {
                        if app.saved(done).is_some() {
                            app.schedule.goals.endpoint.clear();
                        }
                    }
                }
                app.load_schedules();
            })
        });
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let groups = group_names(&app.accounts);
    let known = |owner: &ListOwner| match owner {
        ListOwner::Account(id) => app.account(*id).is_some(),
        ListOwner::Group(group) => groups.contains(group),
        // Global place lists exist, but goals are per account or group.
        ListOwner::Global => false,
    };
    if !app.schedule.goals.owner.as_ref().is_some_and(known) {
        app.schedule.goals.owner = groups.first().cloned().map(ListOwner::Group);
    }
    let Some(owner) = app.schedule.goals.owner.clone() else {
        return;
    };
    let goal = app.schedule.data.goals.iter().find(|g| g.owner == owner);
    let saved = goal.map_or_else(String::new, |g| {
        serde_json::to_string_pretty(&g.profile).unwrap_or_default()
    });
    let enabled = goal.map(|g| g.enabled);
    if app.schedule.goals.from != saved {
        app.schedule.goals.text.clone_from(&saved);
        app.schedule.goals.from = saved;
    }

    let mut chosen = None;
    let mut template = None;
    let mut save = None;
    let mut remove = false;
    section(ui, "Goals", |ui| {
        if std::mem::take(&mut app.schedule.goals.reveal) {
            ui.scroll_to_cursor(Some(egui::Align::TOP));
        }
        setting_row(
            ui,
            "Goal for",
            "An account\u{2019}s own goal comes first.",
            |ui, _| {
                let current = app.owner_label(&owner);
                widgets::select(ui, "Goal for", &current, None, |ui| {
                    let groups = groups.iter().cloned().map(ListOwner::Group);
                    let accounts = app.accounts.iter().map(|a| ListOwner::Account(a.id));
                    for other in groups.chain(accounts) {
                        if widgets::menu_item(ui, Item::new(&app.owner_label(&other))).clicked() {
                            chosen = Some(other);
                            ui.close();
                        }
                    }
                });
            },
        );
        let about = "Starting points to edit. They are not facts about the games today.";
        setting_row(ui, "Templates", about, |ui, _| {
            if ui.add(Button::new("Pet Simulator 99")).clicked() {
                template = Some(PET_SIMULATOR_99);
            }
            if ui.add(Button::new("Blox Fruits")).clicked() {
                template = Some(BLOX_FRUITS);
            }
        });
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            let id = ui.make_persistent_id("goal text");
            let edit = egui::TextEdit::multiline(&mut app.schedule.goals.text)
                .id(id)
                .code_editor()
                .desired_rows(6)
                .desired_width(ui.available_width() - 18.0);
            widgets::labelled(ui, "Goal", edit);
            if let Some(why) = &app.schedule.goals.error {
                widgets::hint(ui, why);
            }
            let typed = !app.schedule.goals.text.trim().is_empty();
            if ui.add(Button::new("Save goal").enabled(typed)).clicked() {
                save = Some(enabled.unwrap_or(false));
            }
        });
        let about = match enabled {
            None => "Save a goal first.",
            Some(_) => {
                "When every check passes, the account is marked as done. A timed switch that \
                 is on then moves to the next account."
            }
        };
        setting_row(ui, "Goal on", about, |ui, _| {
            if ui
                .add(Button::new("Remove goal").enabled(enabled.is_some()))
                .clicked()
            {
                remove = true;
            }
            ui.add_enabled_ui(enabled.is_some(), |ui| {
                let mut on = enabled.unwrap_or(false);
                if switch(ui, &mut on, "Goal on").changed() {
                    save = Some(on);
                }
            });
        });
    });
    endpoint(app, ui);

    if let Some(chosen) = chosen {
        app.schedule.goals.owner = Some(chosen);
        app.schedule.goals.error = None;
        app.schedule.goals.from.clear();
        app.schedule.goals.text.clear();
        return;
    }
    if let Some(template) = template {
        template.clone_into(&mut app.schedule.goals.text);
    }
    if let Some(enabled) = save {
        app.save_goal(owner.clone(), enabled);
    }
    if remove {
        let engine = Arc::clone(&app.engine);
        app.change(async move { engine.remove_goal(&owner).await });
    }
}

/// The address is written, never shown.
fn endpoint(app: &mut App, ui: &mut Ui) {
    let saved = app.schedule.goals.has_endpoint;
    let mut save = false;
    let mut remove = false;
    section(ui, "Condition endpoint", |ui| {
        let about = if saved {
            "An address is saved. It is not shown again."
        } else {
            "A goal with \"ask_endpoint\": true is met only when it answers {\"met\": true}. \
             It is sent the Roblox user ID."
        };
        setting_row(ui, "Saved address", about, |ui, _| {
            let button = Button::new("Remove").name("Remove the condition endpoint");
            remove = saved && ui.add(button).clicked();
        });
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            let id = ui.make_persistent_id("condition endpoint");
            let edit = egui::TextEdit::singleline(&mut app.schedule.goals.endpoint)
                .id(id)
                .password(true)
                .hint_text("https://\u{2026}")
                .desired_width(ui.available_width() - 18.0);
            let field = widgets::labelled(ui, "Condition endpoint address", edit);
            let typed = !app.schedule.goals.endpoint.trim().is_empty();
            if !typed && !field.has_focus() {
                forget(ui.ctx(), id);
            }
            if let Some(why) = &app.schedule.goals.endpoint_error {
                widgets::hint(ui, &format!("{} {}", why.message, why.next_step));
            }
            save = ui
                .add(Button::new("Save condition endpoint").enabled(typed))
                .clicked();
        });
    });
    if save {
        let url = SecretString::from(app.schedule.goals.endpoint.trim());
        app.save_endpoint(Some(url));
    }
    if remove {
        app.save_endpoint(None);
    }
}
