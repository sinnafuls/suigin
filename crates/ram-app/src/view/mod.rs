//! Drawing. Every decision lives in `app`; these turn state into widgets and
//! input into calls on it.

mod detail;
mod dialogs;
mod gate;
mod list;
mod settings;

use eframe::egui::{self, Key, Modifiers, RichText};
use ram_core::Severity;

use crate::account_list::ViewSort;
use crate::app::{App, Page, Phase};
use crate::dialog::Dialog;
use crate::theme;

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.drain();
        if ctx.input(|i| i.viewport().close_requested()) && !self.may_close {
            self.start_exit();
            if !self.may_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        } else if self.may_close && self.exiting {
            self.exiting = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.probe(ctx, frame.info().cpu_usage);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl App {
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let wanted = self.theme_draft.as_ref().unwrap_or(&self.settings.theme);
        if self.applied_theme.as_ref() != Some(wanted) {
            theme::apply(ui.ctx(), wanted);
            self.applied_theme = Some(wanted.clone());
            ui.ctx().request_repaint();
        }
        self.rows_shown = 0;
        if !matches!(self.phase, Phase::Open) {
            gate::show(self, ui);
            return;
        }
        if self.dialog.is_none() {
            self.shortcuts(ui.ctx());
        }
        self.follow_selection();
        if self.unsaved.is_some() {
            egui::Panel::top("unsaved").show(ui, |ui| self.unsaved_banner(ui));
        }
        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        if !self.notices.is_empty() {
            egui::Panel::bottom("notices").show(ui, |ui| self.notices(ui));
        }
        match self.page {
            Page::Accounts => {
                egui::Panel::bottom("status").show(ui, |ui| self.status_line(ui));
                if self.selection.len() > 0 {
                    egui::Panel::right("details")
                        .resizable(true)
                        .default_size(310.0)
                        .size_range(260.0..=520.0)
                        .show(ui, |ui| detail::show(self, ui));
                }
                egui::CentralPanel::default().show(ui, |ui| list::show(self, ui));
            }
            Page::Settings(tab) => settings::show(self, ui, tab),
        }
        dialogs::show(self, ui.ctx());
        if self.exiting {
            egui::Modal::new(egui::Id::unique("saving")).show(ui.ctx(), |ui| {
                ui.set_width(280.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Saving before closing\u{2026}");
                });
                if ui.button("Close without waiting").clicked() {
                    self.may_close = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::CTRL, Key::F) {
            self.page = Page::Accounts;
            self.focus_search = true;
        }
        if pressed(Modifiers::CTRL, Key::N) {
            self.open_add_account();
        }
        if pressed(Modifiers::CTRL, Key::S) {
            self.save_draft();
        }
        if self.page != Page::Accounts {
            if pressed(Modifiers::NONE, Key::Escape) {
                self.open_page(Page::Accounts);
            }
            return;
        }
        if pressed(Modifiers::CTRL, Key::L)
            && let Some(id) = self.selection.only()
        {
            self.open_quick_login(id);
        }
        if pressed(Modifiers::NONE, Key::F2) {
            self.focus_alias = true;
        }
        // The rest must not take keys away from a text field.
        if ctx.text_edit_focused() {
            return;
        }
        if pressed(Modifiers::NONE, Key::Delete) {
            self.ask_remove();
        }
        if pressed(Modifiers::NONE, Key::Escape) {
            self.selection.clear();
            self.search.clear();
        }
        let visible = self.visible();
        if pressed(Modifiers::CTRL, Key::A) {
            self.selection.all(&visible);
        }
        for (key, down) in [(Key::ArrowDown, true), (Key::ArrowUp, false)] {
            for (modifiers, shift) in [(Modifiers::SHIFT, true), (Modifiers::NONE, false)] {
                if pressed(modifiers, key) {
                    self.selection.step(down, shift, &visible);
                    self.scroll_to_cursor = true;
                }
            }
        }
        // Ctrl+C reaches egui as a copy event, not as a key.
        if ctx.input(|i| i.events.contains(&egui::Event::Copy)) && self.selection.len() > 0 {
            self.copy(ctx, detail::Copy::Username);
        }
    }

    fn unsaved_banner(&mut self, ui: &mut egui::Ui) {
        let Some(why) = self.unsaved.clone() else {
            return;
        };
        let bad = theme::status(ui.visuals().dark_mode).bad;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Your changes are not saved.")
                    .strong()
                    .color(bad),
            );
            ui.label(format!("{} {}", why.message, why.next_step));
            if ui.button("Save again").clicked() {
                self.save_again();
            }
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.page == Page::Accounts {
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search (Ctrl+F)")
                        .desired_width(190.0),
                );
                if std::mem::take(&mut self.focus_search) {
                    search.request_focus();
                }
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(sort_name(self.sort))
                    .show_ui(ui, |ui| {
                        for sort in [
                            ViewSort::Manual,
                            ViewSort::RecentlyUsed,
                            ViewSort::LeastRecentlyUsed,
                        ] {
                            ui.selectable_value(&mut self.sort, sort, sort_name(sort));
                        }
                    });
                ui.separator();
                ui.menu_button("Add account", |ui| {
                    if ui.button("With Quick Log In (Ctrl+N)").clicked() {
                        self.open_add_account();
                    }
                    if ui.button("With a cookie\u{2026}").clicked() {
                        self.open_cookie(None);
                    }
                    if ui.button("Import from the original app\u{2026}").clicked() {
                        self.open_import();
                    }
                });
                ui.menu_button("Actions", |ui| self.account_menu(ui));
            } else if ui.button("Back to accounts (Esc)").clicked() {
                self.open_page(Page::Accounts);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .selectable_label(matches!(self.page, Page::Settings(_)), "Settings")
                    .clicked()
                {
                    let next = match self.page {
                        Page::Accounts => Page::Settings(Default::default()),
                        Page::Settings(_) => Page::Accounts,
                    };
                    self.open_page(next);
                }
                let mut hide = self.settings.general.hide_usernames;
                if ui.checkbox(&mut hide, "Hide usernames").changed() {
                    self.editing.general.hide_usernames = hide;
                    self.commit_settings();
                }
            });
        });
    }

    fn status_line(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let total = self.accounts.len();
            let selected = self.selection.len();
            let mut text = format!("{total} account{}", if total == 1 { "" } else { "s" });
            if selected > 0 {
                text = format!("{text}, {selected} selected");
            }
            ui.weak(text);
        });
    }

    fn notices(&mut self, ui: &mut egui::Ui) {
        let shades = theme::status(ui.visuals().dark_mode);
        let mut dismissed = None;
        for (at, notice) in self.notices.iter().enumerate().rev() {
            let (word, shade) = match notice.severity {
                Severity::Info => ("Done", shades.good),
                Severity::Warning => ("Warning", shades.caution),
                Severity::Error => ("Problem", shades.bad),
            };
            ui.horizontal(|ui| {
                if ui.small_button("Dismiss").clicked() {
                    dismissed = Some(at);
                }
                ui.label(RichText::new(word).strong().color(shade));
                let text = format!("{} {}", notice.text.message, notice.text.next_step);
                ui.add(egui::Label::new(text).wrap());
            });
        }
        if let Some(at) = dismissed {
            self.notices.remove(at);
        }
    }
}

fn sort_name(sort: ViewSort) -> &'static str {
    match sort {
        ViewSort::Manual => "My order",
        ViewSort::RecentlyUsed => "Recently used first",
        ViewSort::LeastRecentlyUsed => "Least recently used first",
    }
}

/// A dialog is on screen, or this is the right time to save settings.
pub(crate) fn settled(ctx: &egui::Context, dialog: &Option<Dialog>) -> bool {
    dialog.is_none() && !ctx.input(|i| i.pointer.any_down()) && !ctx.text_edit_focused()
}

/// Removes what a text field remembers, such as its undo history.
pub(crate) fn forget(ctx: &egui::Context, id: egui::Id) {
    ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(id));
}
