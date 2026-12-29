//! One dialog that edits several accounts at once. Every field starts as
//! unchanged; only what is chosen is written, in one save.

use std::collections::HashSet;
use std::sync::Arc;

use eframe::egui::{self, Ui};
use ram_core::account::{DEFAULT_GROUP, GroupKey};
use ram_core::groups::good_name;
use ram_core::instance::ProcessPriority;
use ram_core::{Account, AccountId};

use super::form_row;
use crate::app::App;
use crate::background::update;
use crate::dialog::Dialog;
use crate::draft::{cpu_limit, fps_cap};
use crate::icons::Icon;
use crate::widgets::{self, Button, Item, Tone};

type Run = Box<dyn FnOnce(&mut App)>;

const LABEL: f32 = 110.0;
const UNCHANGED: &str = "Unchanged";
const DEFAULT: &str = "As in settings";

/// A field that is typed into.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Field {
    #[default]
    Keep,
    Set(String),
    /// Back to the global or group default.
    Clear,
}

/// What the user chose. `None` and [`Field::Keep`] leave a field as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Form {
    pub group: Field,
    pub fps_cap: Field,
    pub priority: Option<ProcessPriority>,
    pub cpu_limit: Field,
    /// `Some(None)` follows the settings.
    pub mute: Option<Option<bool>>,
    pub follow_group_relaunch: Option<bool>,
    pub skip_rules: Option<bool>,
    pub skip_memory_scan: Option<bool>,
}

/// A checked [`Form`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Change {
    group: Option<String>,
    fps_cap: Option<Option<u16>>,
    priority: Option<ProcessPriority>,
    cpu_limit: Option<Option<u32>>,
    mute: Option<Option<bool>>,
    follow_group_relaunch: Option<bool>,
    skip_rules: Option<bool>,
    skip_memory_scan: Option<bool>,
}

impl Form {
    /// What to write, or why it cannot be.
    pub(crate) fn change(&self) -> Result<Change, &'static str> {
        let group = match &self.group {
            Field::Keep => None,
            Field::Clear => Some(DEFAULT_GROUP.to_owned()),
            Field::Set(name) if good_name(name.trim()) => Some(name.trim().to_owned()),
            Field::Set(_) => return Err("A group needs a name of at most 50 characters."),
        };
        let fps_cap = match &self.fps_cap {
            Field::Keep => None,
            Field::Clear => Some(None),
            Field::Set(text) => Some(Some(fps_cap(text)?.ok_or("Type the FPS cap.")?)),
        };
        let cpu_limit = match &self.cpu_limit {
            Field::Keep => None,
            Field::Clear => Some(None),
            Field::Set(text) => Some(Some(cpu_limit(text)?.ok_or("Type the processor limit.")?)),
        };
        Ok(Change {
            group,
            fps_cap,
            priority: self.priority,
            cpu_limit,
            mute: self.mute,
            follow_group_relaunch: self.follow_group_relaunch,
            skip_rules: self.skip_rules,
            skip_memory_scan: self.skip_memory_scan,
        })
    }
}

impl Change {
    pub(crate) fn apply(&self, account: &mut Account) {
        fn set<T: Copy>(slot: &mut T, value: Option<T>) {
            if let Some(value) = value {
                *slot = value;
            }
        }
        if let Some(group) = &self.group {
            account.list_under(group.clone());
        }
        set(&mut account.fps_cap, self.fps_cap);
        set(&mut account.priority, self.priority);
        set(&mut account.client.cpu_limit, self.cpu_limit);
        set(&mut account.client.mute, self.mute);
        set(
            &mut account.follow_group_relaunch,
            self.follow_group_relaunch,
        );
        set(&mut account.watch.skip_rules, self.skip_rules);
        set(&mut account.watch.skip_memory_scan, self.skip_memory_scan);
    }
}

pub(crate) struct BatchDialog {
    pub ids: Vec<AccountId>,
    pub form: Form,
    error: Option<&'static str>,
    /// Apply was pressed once with a protected account among them.
    asked: bool,
}

impl App {
    pub(crate) fn open_batch_edit(&mut self) {
        let ids = self.selected();
        if ids.len() < 2 {
            return;
        }
        // The panel's unsaved typing must not overwrite what is set here.
        self.save_draft();
        self.row_menu = false;
        self.dialog = Some(Dialog::Batch(BatchDialog {
            ids,
            form: Form::default(),
            error: None,
            asked: false,
        }));
    }

    pub(crate) fn batch_edit(&mut self, ids: Vec<AccountId>, change: Change) {
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let mut found = HashSet::new();
            let result = engine
                .edit_accounts(&ids, |account| {
                    found.insert(account.id);
                    change.apply(account);
                })
                .await;
            let gone = ids.iter().filter(|id| !found.contains(id)).count();
            update(move |app| {
                if app.saved(result).is_some() {
                    match gone {
                        0 => {}
                        1 => app.info("One account was skipped: it is no longer here."),
                        _ => app.info(format!(
                            "{gone} accounts were skipped: they are no longer here."
                        )),
                    }
                }
                app.refetch();
            })
        });
    }
}

/// One choice of a select: what it is called and what it stands for.
fn choose<T: Clone + PartialEq>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    choices: &[(T, &str)],
    same: impl Fn(&T, &T) -> bool,
) {
    let current = choices
        .iter()
        .find(|c| same(&c.0, value))
        .map_or("", |c| c.1);
    let width = Some(ui.available_width());
    widgets::select(ui, name, current, width, |ui| {
        for (choice, words) in choices {
            if widgets::menu_item(ui, Item::new(words)).clicked() && !same(choice, value) {
                value.clone_from(choice);
            }
        }
    });
}

fn pick<T: Clone + PartialEq>(ui: &mut Ui, label: &str, value: &mut T, choices: &[(T, &str)]) {
    form_row(ui, label, LABEL, |ui, _| {
        choose(ui, label, value, choices, T::eq);
    });
}

/// A select, and a field under it while a value is to be set.
fn typed(ui: &mut Ui, label: &str, hint: &str, field: &mut Field) {
    let choices = [
        (Field::Keep, UNCHANGED),
        (Field::Set(String::new()), "Set to\u{2026}"),
        (Field::Clear, DEFAULT),
    ];
    form_row(ui, label, LABEL, |ui, _| {
        choose(ui, label, field, &choices, |a, b| {
            std::mem::discriminant(a) == std::mem::discriminant(b)
        });
    });
    if let Field::Set(text) = field {
        value_row(ui, &format!("New {label}"), hint, text);
    }
}

fn value_row(ui: &mut Ui, label: &str, hint: &str, text: &mut String) {
    form_row(ui, label, LABEL, |ui, id| {
        let edit = egui::TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(f32::INFINITY);
        widgets::field(ui, edit).labelled_by(id);
    });
}

fn group_row(ui: &mut Ui, field: &mut Field, groups: &[String]) {
    let shown = match field {
        Field::Keep => UNCHANGED.to_owned(),
        Field::Clear => "The default group".to_owned(),
        Field::Set(name) => match groups.contains(name) {
            true => GroupKey::parse(name).name,
            false => "New group".to_owned(),
        },
    };
    form_row(ui, "Group", LABEL, |ui, _| {
        let width = Some(ui.available_width());
        widgets::select(ui, "Group", &shown, width, |ui| {
            if widgets::menu_item(ui, Item::new(UNCHANGED)).clicked() {
                *field = Field::Keep;
            }
            if widgets::menu_item(ui, Item::new("The default group")).clicked() {
                *field = Field::Clear;
            }
            for group in groups.iter().filter(|g| *g != DEFAULT_GROUP) {
                if widgets::menu_item(ui, Item::new(&GroupKey::parse(group).name)).clicked() {
                    *field = Field::Set(group.clone());
                }
            }
            ui.separator();
            if widgets::menu_item(ui, Item::new("New group\u{2026}").icon(Icon::Plus)).clicked() {
                *field = Field::Set(String::new());
            }
        });
    });
    if let Field::Set(name) = field
        && !groups.contains(name)
    {
        value_row(ui, "New group name", "Group name", name);
    }
}

fn fields(ui: &mut Ui, form: &mut Form, groups: &[String]) {
    group_row(ui, &mut form.group, groups);
    typed(ui, "FPS cap", "60", &mut form.fps_cap);
    let priority = [
        (None, UNCHANGED),
        (Some(ProcessPriority::Low), "Low"),
        (Some(ProcessPriority::BelowNormal), "Below normal"),
        (Some(ProcessPriority::Normal), "Normal"),
        (Some(ProcessPriority::AboveNormal), "Above normal"),
    ];
    pick(ui, "Priority", &mut form.priority, &priority);
    typed(ui, "Processors", "0 for all", &mut form.cpu_limit);
    let sound = [
        (None, UNCHANGED),
        (Some(Some(true)), "Muted"),
        (Some(Some(false)), "Not muted"),
        (Some(None), DEFAULT),
    ];
    pick(ui, "Sound", &mut form.mute, &sound);
    let rejoin = [
        (None, UNCHANGED),
        (Some(true), "Follow the group"),
        (Some(false), "Each its own"),
    ];
    pick(ui, "Rejoin rules", &mut form.follow_group_relaunch, &rejoin);
    let close = [
        (None, UNCHANGED),
        (Some(true), "Never close them"),
        (Some(false), DEFAULT),
    ];
    pick(ui, "Watcher", &mut form.skip_rules, &close);
    let memory = [
        (None, UNCHANGED),
        (Some(true), "Never read it"),
        (Some(false), DEFAULT),
    ];
    pick(ui, "Client memory", &mut form.skip_memory_scan, &memory);
}

pub(super) fn dialog(app: &App, ui: &mut Ui, d: &mut BatchDialog) -> Option<Run> {
    widgets::dialog_title(ui, &format!("Edit {} accounts", d.ids.len()));
    let before = d.form.clone();
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 200.0).max(120.0))
        .show(ui, |ui| fields(ui, &mut d.form, &app.all_groups()));
    if d.form != before {
        d.error = None;
    }
    if let Some(error) = d.error {
        widgets::remark(ui, Icon::Warn, Tone::Warning, error);
    }
    let protected = app.protected_count(&d.ids);
    if d.asked && protected > 0 {
        let note = match protected {
            1 => "One of them is protected. Change it too?".to_owned(),
            count => format!("{count} of them are protected. Change them too?"),
        };
        widgets::text(ui, &note);
    }
    let words = match d.asked && protected > 0 {
        true => "Apply anyway",
        false => "Apply",
    };
    let apply = Button::new(words)
        .primary()
        .enabled(d.form != Form::default());
    let answers = widgets::footer(ui, &[], &[Button::new("Cancel"), apply]);
    if answers[0].clicked() {
        return Some(Box::new(|app: &mut App| app.dialog = None));
    }
    if !answers[1].clicked() {
        return None;
    }
    match d.form.change() {
        Err(why) => d.error = Some(why),
        Ok(_) if protected > 0 && !d.asked => d.asked = true,
        Ok(change) => {
            let ids = d.ids.clone();
            return Some(Box::new(move |app: &mut App| {
                app.dialog = None;
                app.batch_edit(ids, change);
            }));
        }
    }
    None
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
