//! Drawing. Every decision lives in `app`; these turn state into widgets and
//! input into calls on it.
//!
//! A page is a variant of [`Page`] and a file that exports a [`PageDef`].

mod accounts;
pub(crate) mod batch;
mod browser_at;
mod client_menu;
mod detail;
mod dialogs;
mod frame;
mod games;
mod gate;
pub(crate) mod goals;
mod groups;
mod history;
mod launch_bar;
mod list;
pub(crate) mod native_menu;
mod palette;
mod regions;
mod report;
mod running;
mod schedules;
pub(crate) mod scripts;
pub(crate) mod settings;
pub(crate) mod toasts;
mod tools;
mod transfer;

pub(crate) use games::{GameDialog, GameTab, Games};
pub(crate) use groups::{GroupDialog, GroupTab, GroupsPage, ServerForm};
#[cfg(test)]
pub(crate) use groups::{hotkey_text, windows::Layout, windows::place_words};
pub(crate) use tools::{ToolDialog, Tools};
pub(crate) use transfer::Transfer;

use eframe::egui::{self, Key, Modifiers, Ui};

pub(crate) use palette::PaletteState;
pub(crate) use settings::config::ConfigPage;

use crate::app::{App, Phase, Tab};
use crate::dialog::Dialog;
use crate::icons::Icon;
use crate::theme::{self, Type};
use crate::widgets::{self, Button};
use crate::win;

pub(crate) use history::HistoryView;
pub(crate) use running::Running;
pub(crate) use schedules::{ScheduleDialog, SchedulePage};
pub(crate) use scripts::{ScriptDialog, ScriptsView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Accounts,
    Running,
    Groups,
    Games,
    Scripts,
    Schedules,
    Settings,
}

pub(crate) struct PageDef {
    pub title: &'static str,
    pub icon: Icon,
    /// At the foot of the sidebar.
    pub foot: bool,
    /// A number beside the name in the sidebar.
    pub count: fn(&App) -> Option<usize>,
    /// The page's controls in the title bar.
    pub actions: fn(&mut App, &mut Ui),
    /// Keys the page handles. Not called while a dialog is open.
    pub keys: fn(&mut App, &egui::Context),
    /// The content below the title bar.
    pub show: fn(&mut App, &mut Ui),
}

impl Page {
    /// In sidebar order. Ctrl+1 to Ctrl+6 pick the ones not at the foot.
    pub const ALL: [Self; 7] = [
        Self::Accounts,
        Self::Running,
        Self::Groups,
        Self::Games,
        Self::Schedules,
        Self::Scripts,
        Self::Settings,
    ];

    pub fn def(self) -> &'static PageDef {
        match self {
            Self::Accounts => &accounts::PAGE,
            Self::Running => &running::PAGE,
            Self::Games => &games::PAGE,
            Self::Scripts => &scripts::PAGE,
            Self::Schedules => &schedules::PAGE,
            Self::Groups => &groups::PAGE,
            Self::Settings => &settings::PAGE,
        }
    }

    /// Whether this page is offered. Scripts needs an approved script host
    /// folder, so that nothing about it shows for people without an executor.
    pub fn offered(self, app: &App) -> bool {
        match self {
            Self::Scripts => !app.settings.scripts.hosts.is_empty(),
            _ => true,
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.drain();
        self.tick_services(ctx);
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
            theme::apply(ui.ctx(), wanted, self.animate);
            self.applied_theme = Some(wanted.clone());
            ui.ctx().request_repaint();
        }
        self.rows_shown = 0;
        // Read every frame, so that an unused press does not linger.
        self.menu_key = self.frame.as_ref().is_some_and(win::Frame::take_menu_key);
        self.narrow = ui.ctx().content_rect().width() < theme::NARROW;
        let open = matches!(self.phase, Phase::Open);
        // The hotkey field takes every key while it records.
        let recording = self.page == Page::Groups && self.groups.recording;
        if open && self.dialog.is_none() && !self.exiting && !recording {
            self.shortcuts(ui.ctx());
        }
        let mut blocked = Vec::new();
        if open {
            self.follow_selection();
            frame::sidebar(self, ui);
            let controls = frame::title_bar(self, ui, Some(self.page));
            blocked.extend(controls);
            let central = egui::Frame::new().fill(widgets::palette(ui).background);
            egui::CentralPanel::default()
                .frame(central)
                .show(ui, |ui| (self.page.def().show)(self, ui));
            toasts::show(self, ui.ctx());
            blocked.extend(dialogs::show(self, ui.ctx()));
        } else {
            blocked.extend(frame::title_bar(self, ui, None));
            gate::show(self, ui);
        }
        if self.exiting {
            self.saving_dialog(ui.ctx());
        }
        native_menu::show(self, ui.ctx());
        self.load_pictures(ui.ctx());
        frame::report_regions(self, ui.ctx(), blocked);
    }

    fn saving_dialog(&mut self, ctx: &egui::Context) {
        widgets::dialog(ctx, 320.0, |ui| {
            widgets::working(ui, "Saving before closing\u{2026}");
            if ui.add(Button::new("Close without waiting")).clicked() {
                self.may_close = true;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::CTRL, Key::K) {
            self.open_palette();
        }
        // The config editor has its own Ctrl+F and Ctrl+S.
        let config = self.page == Page::Settings && self.settings_tab == Tab::Config;
        if config && pressed(Modifiers::CTRL, Key::S) {
            self.save_config();
        }
        if !config && pressed(Modifiers::CTRL, Key::F) {
            self.open_accounts();
            self.focus_search = true;
        }
        if pressed(Modifiers::CTRL, Key::N) {
            self.open_add_account();
        }
        if pressed(Modifiers::CTRL, Key::S) {
            self.save_draft();
        }
        if pressed(Modifiers::CTRL, Key::Comma) {
            self.open_page(Page::Settings);
        }
        let numbers = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
        ];
        let sections: Vec<Page> = Page::ALL
            .into_iter()
            .filter(|page| !page.def().foot && page.offered(self))
            .collect();
        for (key, page) in numbers.into_iter().zip(sections) {
            if pressed(Modifiers::CTRL, key) {
                self.open_page(page);
            }
        }
        (self.page.def().keys)(self, ctx);
    }

    pub(crate) fn open_accounts(&mut self) {
        if self.page != Page::Accounts {
            self.open_page(Page::Accounts);
        }
    }
}

/// A setting or field name with its control on the same line.
pub(crate) fn form_row(
    ui: &mut Ui,
    label: &str,
    label_width: f32,
    control: impl FnOnce(&mut Ui, egui::Id),
) {
    ui.horizontal(|ui| {
        let colour = widgets::palette(ui).text3;
        let size = egui::vec2(label_width, theme::CONTROL);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let id = ui
            .allocate_ui_with_layout(size, layout, |ui| {
                ui.set_min_width(label_width);
                ui.label(Type::Body.text(label).color(colour)).id
            })
            .inner;
        control(ui, id);
    });
}

/// A dialog is on screen, or this is the right time to save settings.
pub(crate) fn settled(ctx: &egui::Context, dialog: &Option<Dialog>) -> bool {
    dialog.is_none() && !ctx.input(|i| i.pointer.any_down()) && !ctx.text_edit_focused()
}

/// Removes what a text field remembers, such as its undo history.
pub(crate) fn forget(ctx: &egui::Context, id: egui::Id) {
    ctx.data_mut(|data| data.remove::<egui::text_edit::TextEditState>(id));
}
