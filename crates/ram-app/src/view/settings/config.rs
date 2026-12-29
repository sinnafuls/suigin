//! The settings as text, in a code editor.

use eframe::egui::{self, Align, Layout, Ui};

use crate::app::{App, Tab};
use crate::config::{self, Base, Checked, Now};
use crate::editor::{Editor, Selection, language};
use crate::theme::Type;
use crate::view::Page;
use crate::widgets::{self, Button, Tone};

/// The status line of the editor stays free of notices.
const STATUS: f32 = 24.0;
const NAME: &str = "Config";

pub(crate) struct ConfigPage {
    pub text: String,
    /// The text of the settings as they are.
    saved: String,
    base: Base,
    pub editor: Editor,
}

impl Default for ConfigPage {
    fn default() -> Self {
        Self {
            text: String::new(),
            saved: String::new(),
            base: Base::default(),
            editor: Editor::new(&language::TOML),
        }
    }
}

impl ConfigPage {
    pub fn changed(&self) -> bool {
        self.text != self.saved
    }

    pub fn discard(&mut self) {
        self.text.clone_from(&self.saved);
        self.editor.problems.clear();
    }
}

impl App {
    /// Follows changes made elsewhere, unless there is something unsaved.
    fn refresh_config(&mut self) {
        if self.config.changed() {
            return;
        }
        let names = self.all_groups();
        let (text, base) = config::render(Now {
            settings: &self.settings,
            grouping: &self.groups.data,
            names: &names,
        });
        self.config.base = base;
        if text != self.config.saved {
            self.config.text.clone_from(&text);
            self.config.saved = text;
        }
    }

    fn check_config(&self) -> Checked {
        let names = self.all_groups();
        let now = Now {
            settings: &self.settings,
            grouping: &self.groups.data,
            names: &names,
        };
        config::check(&self.config.text, &self.config.base, now)
    }

    /// Saves the config page. False when the text has an error, which is shown.
    pub(crate) fn save_config(&mut self) -> bool {
        if !self.config.changed() {
            return true;
        }
        let checked = self.check_config();
        let good = checked.good();
        self.config.editor.problems = checked.problems;
        if !good {
            if self.page != Page::Settings || self.settings_tab != Tab::Config {
                self.open_settings(Tab::Config);
            }
            let mut problems = self.config.editor.problems.iter();
            let error = problems.find(|p| p.tone == Tone::Error);
            if let Some(at) = error.map(|p| p.range.start) {
                self.config.editor.select(Selection::at(at));
            }
            self.warn(
                "The config was not saved.",
                "Fix what is underlined in red, then save again.",
            );
            return false;
        }
        self.editing = checked.settings;
        self.commit_settings();
        for group in checked.groups {
            self.save_group(group);
        }
        self.config.discard();
        self.refresh_config();
        true
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    app.refresh_config();
    app.toasts.foot = STATUS;
    let changed = app.config.changed();
    let (mut save, mut undo) = (false, false);
    let margin = egui::Margin::symmetric(16, 10);
    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(Type::Dialog.text(NAME));
            let state = if changed { "Not saved" } else { "Saved" };
            widgets::hint(ui, state);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = Button::new("Save").name("Save the config").primary();
                save = ui.add(button.enabled(changed)).clicked();
                let button = Button::new("Undo changes").enabled(changed);
                undo = ui.add(button).clicked();
            });
        });
    });
    let page = &mut app.config;
    if page.editor.show(ui, NAME, &mut page.text).changed() {
        app.config.editor.problems = app.check_config().problems;
    }
    if undo {
        app.config.discard();
    }
    if save {
        app.save_config();
    }
}
