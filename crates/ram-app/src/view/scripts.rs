//! The Scripts page: the library of scripts, the text of each one in the
//! editor, and which accounts run it.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use eframe::egui::{self, Sense, Ui, WidgetInfo, accesskit::Role, vec2};
use ram_core::AccountId;
use ram_core::scripts::{
    AccountScript, MAX_SCRIPT_BYTES, MAX_SCRIPT_NAME_CHARS, script_name_problem,
};
use uuid::Uuid;

use super::PageDef;
use crate::app::App;
use crate::background::update;
use crate::dialog::Dialog;
use crate::editor::{Editor, language};
use crate::icons::Icon;
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Tone};

pub(super) const PAGE: PageDef = PageDef {
    title: "Scripts",
    icon: Icon::Code,
    foot: false,
    count: |app| {
        let count = app.script_view.library.len();
        (count > 0).then_some(count)
    },
    actions,

    keys,
    show,
};

/// A script as it was when it was last opened or saved.
#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    id: Uuid,
    name: String,
    text: String,
    accounts: BTreeSet<AccountId>,
}

pub(crate) struct ScriptsView {
    pub library: Vec<AccountScript>,
    pub selected: Option<Uuid>,
    pub name: String,
    pub text: String,
    pub accounts: BTreeSet<AccountId>,
    pub search: String,
    pub error: Option<String>,
    pub editor: Editor,
    saved: Option<Snapshot>,
}

impl Default for ScriptsView {
    fn default() -> Self {
        Self {
            library: Vec::new(),
            selected: None,
            name: String::new(),
            text: String::new(),
            accounts: BTreeSet::new(),
            search: String::new(),
            error: None,
            editor: Editor::new(&language::LUAU),
            saved: None,
        }
    }
}

impl ScriptsView {
    fn snapshot(&self) -> Option<Snapshot> {
        self.selected.map(|id| Snapshot {
            id,
            name: self.name.clone(),
            text: self.text.clone(),
            accounts: self.accounts.clone(),
        })
    }

    pub fn dirty(&self) -> bool {
        self.selected.is_some() && self.snapshot() != self.saved
    }

    /// The script as it is now in the fields.
    pub fn to_script(&self) -> Option<AccountScript> {
        let id = self.selected?;
        Some(AccountScript {
            id,
            name: self.name.clone(),
            body: self.text.clone(),
            accounts: self.accounts.iter().copied().collect(),
        })
    }

    /// Shows a script of the library in the fields.
    pub(crate) fn open(&mut self, script: &AccountScript) {
        self.selected = Some(script.id);
        self.name.clone_from(&script.name);
        self.text.clone_from(&script.body);
        self.accounts.clear();
        self.accounts.extend(script.accounts.iter().copied());
        self.error = None;
        self.search.clear();
        self.saved = Some(Snapshot {
            id: script.id,
            name: script.name.clone(),
            text: script.body.clone(),
            accounts: self.accounts.clone(),
        });
    }

    pub(crate) fn open_id(&mut self, id: Uuid) {
        if let Some(script) = self.library.iter().find(|s| s.id == id).cloned() {
            self.open(&script);
        }
    }

    /// Follows the library from the engine, unless the fields hold changes.
    pub(crate) fn follow(&mut self, library: Vec<AccountScript>) {
        self.library = library;
        if self.dirty() {
            return;
        }
        match self.selected {
            Some(id) => match self.library.iter().find(|s| s.id == id).cloned() {
                Some(script) => self.open(&script),
                None => self.clear(),
            },
            None => {
                if let Some(first) = self.library.first().cloned() {
                    self.open(&first);
                }
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.selected = None;
        self.name.clear();
        self.text.clear();
        self.accounts.clear();
        self.error = None;
        self.search.clear();
        self.saved = None;
    }

    /// Drops what is not saved: the fields go back to what the library holds.
    pub(crate) fn discard(&mut self) {
        let id = self.selected;
        self.saved = None;
        match id.and_then(|id| self.library.iter().find(|s| s.id == id).cloned()) {
            Some(script) => self.open(&script),
            None => self.clear(),
        }
    }

    /// A script was saved: it is now what the fields say.
    pub(crate) fn confirm_saved(&mut self, saved: AccountScript) {
        match self.library.iter_mut().find(|s| s.id == saved.id) {
            Some(known) => known.clone_from(&saved),
            None => self.library.push(saved.clone()),
        }
        self.open(&saved);
    }

    /// A name no script has yet.
    fn fresh_name(&self) -> String {
        for number in 1u32.. {
            let name = format!("Script {number}");
            let taken = self
                .library
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&name));
            if !taken {
                return name;
            }
        }
        "Script".to_owned()
    }

    /// A name from a file, made unique against the library.
    fn name_from(&self, stem: &str) -> String {
        let base: String = stem
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_SCRIPT_NAME_CHARS - 4)
            .collect();
        let base = base.trim();
        let base = if base.is_empty() {
            "Imported script"
        } else {
            base
        };
        for number in 1u32.. {
            let name = match number {
                1 => base.to_owned(),
                n => format!("{base} {n}"),
            };
            let taken = self
                .library
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&name));
            if !taken {
                return name;
            }
        }
        base.to_owned()
    }
}

/// What the page asks before it does something.
pub(crate) enum ScriptDialog {
    Delete {
        id: Uuid,
        name: String,
    },
    /// There are changes not saved.
    Leave {
        to: LeaveTo,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeaveTo {
    Script(Uuid),
    New,
    /// The app is closing.
    Exit,
}

type Run = Box<dyn FnOnce(&mut App)>;

impl App {
    /// Opens another script, asking first when the fields hold changes.
    pub(crate) fn select_script(&mut self, id: Uuid) {
        if self.script_view.selected == Some(id) {
            return;
        }
        if self.script_view.dirty() {
            self.dialog = Some(Dialog::Scripts(ScriptDialog::Leave {
                to: LeaveTo::Script(id),
            }));
            return;
        }
        self.script_view.open_id(id);
    }

    /// A new, empty script, saved at once so that it has an id.
    pub(crate) fn new_script(&mut self) {
        if self.script_view.dirty() {
            self.dialog = Some(Dialog::Scripts(ScriptDialog::Leave { to: LeaveTo::New }));
            return;
        }
        self.create_script();
    }

    fn create_script(&mut self) {
        let name = self.script_view.fresh_name();
        let script = AccountScript {
            id: Uuid::new_v4(),
            name,
            body: "-- Your script. It runs only in the client of the account you give it to.\n"
                .to_owned(),
            accounts: Vec::new(),
        };
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let result = engine.save_script(script).await;
            update(move |app| {
                if let Some(saved) = app.saved(result) {
                    app.script_view.confirm_saved(saved);
                }
                app.refetch();
            })
        });
    }

    /// Does what was asked once changes in the fields are dropped or there were
    /// none.
    pub(crate) fn leave_script(&mut self, to: LeaveTo) {
        match to {
            LeaveTo::Script(id) => self.script_view.open_id(id),
            LeaveTo::New => self.create_script(),
            LeaveTo::Exit => {}
        }
    }

    /// Saves the fields. Refused while the name is not one a script can have.
    pub(crate) fn save_current_script(&mut self) {
        let Some(script) = self.script_view.to_script() else {
            return;
        };
        if let Some(why) = script_name_problem(&script.name) {
            self.script_view.error = Some(why.to_owned());
            return;
        }
        self.script_view.error = None;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let result = engine.save_script(script).await;
            update(move |app| {
                match app.saved(result) {
                    Some(saved) => {
                        app.script_view.confirm_saved(saved);
                        app.info("The script is saved.");
                    }
                    // Such as a name another script has: shown beside the name.
                    None => {
                        app.script_view.error = app.notices.last().map(|n| n.text.message.clone())
                    }
                }
                app.refetch();
            })
        });
    }

    /// Saves the fields, then closes the app as `start_exit` does.
    pub(crate) fn save_script_and_exit(&mut self) {
        let Some(script) = self.script_view.to_script() else {
            self.script_view.discard();
            self.start_exit();
            return;
        };
        if let Some(why) = script_name_problem(&script.name) {
            self.script_view.error = Some(why.to_owned());
            self.dialog = None;
            return;
        }
        self.script_view.error = None;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let result = engine.save_script(script).await;
            update(move |app| {
                if let Some(saved) = app.saved(result) {
                    app.script_view.confirm_saved(saved);
                    app.refetch();
                    app.start_exit();
                } else {
                    app.refetch();
                }
            })
        });
    }

    pub(crate) fn delete_script(&mut self, id: Uuid) {
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let result = engine.delete_script(id).await;
            update(move |app| {
                if app.saved(result).is_some() && app.script_view.selected == Some(id) {
                    app.script_view.clear();
                }
                if app.script_view.selected.is_none() {
                    app.script_view.dirty();
                }
                app.refetch();
            })
        });
    }

    /// Reads a script from a file the user chooses and adds it to the library.
    pub(crate) fn import_script(&mut self) {
        let pick = Arc::clone(&self.platform.pick_script_file);
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            let read = picked.ok().flatten().map(|path| read_script_file(&path));
            update(move |app| match read {
                None => {}
                Some(Err(why)) => app.warn(why, "Choose a .lua or .luau text file."),
                Some(Ok((stem, body))) => {
                    let name = app.script_view.name_from(&stem);
                    let script = AccountScript {
                        id: Uuid::new_v4(),
                        name,
                        body,
                        accounts: Vec::new(),
                    };
                    let engine = Arc::clone(&app.engine);
                    app.background.write(async move {
                        let result = engine.save_script(script).await;
                        update(move |app| {
                            if let Some(saved) = app.saved(result) {
                                let name = saved.name.clone();
                                app.script_view.confirm_saved(saved);
                                app.info(format!("{name} was added to the library."));
                            }
                            app.refetch();
                        })
                    });
                }
            })
        });
    }
}

/// The text of a chosen script file, and its name from the file name.
fn read_script_file(path: &Path) -> Result<(String, String), &'static str> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|_| "That file could not be opened.")?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_SCRIPT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "That file could not be read.")?;
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err("That file is too large for a script. A script has at most 64 KB of text.");
    }
    let text = String::from_utf8(bytes).map_err(|_| "That file is not plain text.")?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported script")
        .to_owned();
    Ok((stem, text))
}

fn actions(app: &mut App, ui: &mut Ui) {
    if ui.add(Button::new("New script").icon(Icon::Plus)).clicked() {
        app.new_script();
    }
    if ui
        .add(Button::new("Import\u{2026}").icon(Icon::Download))
        .clicked()
    {
        app.import_script();
    }
}

fn keys(app: &mut App, ctx: &egui::Context) {
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S))
        && app.script_view.dirty()
    {
        app.save_current_script();
    }
}

fn show(app: &mut App, ui: &mut Ui) {
    app.toasts.foot = 24.0;
    let width = if app.narrow { 180.0 } else { 260.0 };
    egui::Panel::left("script list")
        .resizable(false)
        .exact_size(width)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(8))
        .show(ui, |ui| {
            let edge = ui.clip_rect();
            ui.painter().vline(
                edge.right() - 0.5,
                edge.y_range(),
                (1.0, widgets::palette(ui).border),
            );
            list(app, ui);
        });

    if app.script_view.selected.is_none() {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(24.0);
            widgets::hint(
                ui,
                "No script is open. Press New script, or Import a .lua or .luau file.",
            );
        });
        return;
    }

    egui::Panel::bottom("script accounts")
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 8)))
        .show(ui, |ui| accounts(app, ui));

    egui::CentralPanel::default()
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 8)))
        .show(ui, |ui| {
            head(app, ui);
            if let Some(why) = app.script_view.error.clone() {
                widgets::remark(ui, Icon::Warn, Tone::Warning, &why);
            }
            let text = &mut app.script_view.text;
            app.script_view.editor.show(ui, "Script body", text);
        });
}

fn list(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    ui.spacing_mut().item_spacing.y = 2.0;
    if app.script_view.library.is_empty() {
        widgets::hint(ui, "No scripts yet.");
        return;
    }
    let mut pick = None;
    egui::ScrollArea::vertical()
        .id_salt("scripts")
        .auto_shrink(false)
        .show(ui, |ui| {
            for script in &app.script_view.library {
                let on = app.script_view.selected == Some(script.id);
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &script.name));
                if on {
                    ui.painter()
                        .rect_filled(rect, theme::RADIUS_CONTROL, p.selected);
                } else if response.hovered() {
                    ui.painter()
                        .rect_filled(rect, theme::RADIUS_CONTROL, p.hover);
                }
                widgets::line(
                    ui.painter(),
                    rect.left_center() + vec2(10.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    rect.width() - 20.0,
                    &script.name,
                    if on { Type::Strong } else { Type::Body },
                    if on { p.text } else { p.text2 },
                );
                if response.clicked() {
                    pick = Some(script.id);
                }
            }
        });
    if let Some(id) = pick {
        app.select_script(id);
    }
}

fn head(app: &mut App, ui: &mut Ui) {
    let dirty = app.script_view.dirty();
    let mut save = false;
    let mut delete = false;
    ui.horizontal(|ui| {
        ui.label(Type::Secondary.text("Name"));
        let edit = egui::TextEdit::singleline(&mut app.script_view.name)
            .id_salt("script name")
            .char_limit(MAX_SCRIPT_NAME_CHARS)
            .hint_text("Script name")
            .desired_width(240.0);
        let response = widgets::field(ui, edit);
        response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Script name"));
        if response.changed() {
            app.script_view.error = None;
        }
        save = ui
            .add(
                Button::new("Save")
                    .name("Save script")
                    .primary()
                    .enabled(dirty),
            )
            .clicked();
        delete = ui
            .add(Button::new("Delete").name("Delete script").danger())
            .clicked();
    });
    if save {
        app.save_current_script();
    }
    if delete {
        let name = app.script_view.name.trim().to_owned();
        if let Some(id) = app.script_view.selected {
            app.dialog = Some(Dialog::Scripts(ScriptDialog::Delete { id, name }));
        }
    }
}

fn accounts(app: &mut App, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 4.0;
    widgets::hint(
        ui,
        "These accounts run this script. Nothing is written until Scripts for each account is on in Settings, Scripts.",
    );
    let edit = egui::TextEdit::singleline(&mut app.script_view.search)
        .id_salt("search script accounts")
        .hint_text("Search accounts")
        .desired_width(240.0);
    widgets::field(ui, edit)
        .widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search accounts"));
    let needle = app.script_view.search.trim().to_lowercase();
    let found: Vec<(AccountId, String)> = app
        .accounts
        .iter()
        .map(|a| (a.id, app.name_of(a.id)))
        .filter(|(_, name)| name.to_lowercase().contains(&needle))
        .collect();
    if found.is_empty() {
        widgets::hint(ui, "No account matches.");
        return;
    }
    let mut toggled: Vec<(AccountId, bool)> = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("script accounts")
        .max_height(110.0)
        .show(ui, |ui| {
            for (id, name) in &found {
                let mut on = app.script_view.accounts.contains(id);
                if widgets::checkbox(ui, &mut on, name).changed() {
                    toggled.push((*id, on));
                }
            }
        });
    for (id, on) in toggled {
        if on {
            app.script_view.accounts.insert(id);
        } else {
            app.script_view.accounts.remove(&id);
        }
    }
}

/// The dialogs of this page.
pub(super) fn dialog(app: &App, ui: &mut Ui, dialog: &mut ScriptDialog) -> Option<Run> {
    let _ = app;
    match dialog {
        ScriptDialog::Delete { id, name } => {
            let id = *id;
            let title = if name.is_empty() {
                "Delete this script?".to_owned()
            } else {
                format!("Delete \u{201c}{name}\u{201d}?")
            };
            widgets::dialog_title(ui, &title);
            widgets::text(
                ui,
                "It is removed from the library and from the autoexec folders of its accounts. Your own scripts there are kept.",
            );
            let answers = widgets::footer(
                ui,
                &[],
                &[Button::new("Cancel"), Button::new("Delete").danger()],
            );
            if answers[0].clicked() {
                return Some(Box::new(|app: &mut App| app.dialog = None));
            }
            if answers[1].clicked() {
                return Some(Box::new(move |app: &mut App| {
                    app.dialog = None;
                    app.delete_script(id);
                }));
            }
            None
        }
        ScriptDialog::Leave { to } if *to == LeaveTo::Exit => {
            widgets::dialog_title(ui, "Save the script first?");
            widgets::text(ui, "This script has changes that are not saved.");
            let answers = widgets::footer(
                ui,
                &[Button::new("Discard changes").danger()],
                &[
                    Button::new("Keep editing"),
                    Button::new("Save and close").primary(),
                ],
            );
            if answers[0].clicked() {
                return Some(Box::new(|app: &mut App| {
                    app.dialog = None;
                    app.script_view.discard();
                    app.start_exit();
                }));
            }
            if answers[1].clicked() {
                return Some(Box::new(|app: &mut App| app.dialog = None));
            }
            if answers[2].clicked() {
                return Some(Box::new(|app: &mut App| app.save_script_and_exit()));
            }
            None
        }
        ScriptDialog::Leave { to } => {
            let to = *to;
            widgets::dialog_title(ui, "Discard the changes to this script?");
            widgets::text(ui, "It has changes that are not saved.");
            let answers = widgets::footer(
                ui,
                &[],
                &[
                    Button::new("Keep editing").primary(),
                    Button::new("Discard changes").danger(),
                ],
            );
            if answers[0].clicked() {
                return Some(Box::new(|app: &mut App| app.dialog = None));
            }
            if answers[1].clicked() {
                return Some(Box::new(move |app: &mut App| {
                    app.dialog = None;
                    app.leave_script(to);
                }));
            }
            None
        }
    }
}
