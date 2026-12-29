//! The accounts page: list or faces, side panel and launch bar.

use eframe::egui::{self, Key, Modifiers, Rect, Sense, Ui, vec2};

use crate::account_list::ViewSort;
use crate::app::{App, Zone};
use crate::icons::Icon;
use crate::theme;
use crate::view::{PageDef, detail, launch_bar, list, tools};
use crate::widgets::{self, Button, Item};

pub(super) const PAGE: PageDef = PageDef {
    title: "Accounts",
    icon: Icon::Account,
    foot: false,
    count: |app| Some(app.accounts.len()),
    actions,
    keys,
    show,
};

const SORTS: [(ViewSort, &str); 3] = [
    (ViewSort::Manual, "My order"),
    (ViewSort::RecentlyUsed, "Recently used first"),
    (ViewSort::LeastRecentlyUsed, "Least recently used first"),
];

fn actions(app: &mut App, ui: &mut Ui) {
    if app.tools.is_some() {
        // Ctrl+F asks for the list again.
        if !app.focus_search {
            return;
        }
        app.tools = None;
    }
    app.checking_button(ui);
    let narrow = app.narrow;
    let width = if narrow { 150.0 } else { 168.0 };
    let search = widgets::field(
        ui,
        egui::TextEdit::singleline(&mut app.search)
            .hint_text("Filter accounts")
            .desired_width(width - 20.0),
    );
    search.widget_info(|| {
        egui::WidgetInfo::labeled(egui::accesskit::Role::TextInput, true, "Filter accounts")
    });
    if std::mem::take(&mut app.focus_search) {
        search.request_focus();
    }
    let current = SORTS
        .iter()
        .find(|(sort, _)| *sort == app.sort)
        .map_or("", |s| s.1);
    widgets::select(ui, "Sort", current, None, |ui| {
        for (sort, name) in SORTS {
            let item = Item::new(name);
            let item = if sort == app.sort {
                item.icon(Icon::Check)
            } else {
                item
            };
            if widgets::menu_item(ui, item).clicked() {
                app.sort = sort;
            }
        }
        ui.separator();
        let item = Item::new("Sort all accounts by name\u{2026}").enabled(app.accounts.len() > 1);
        if widgets::menu_item(ui, item).clicked() {
            app.dialog = Some(crate::dialog::Dialog::SortByName);
        }
    });
    let (icon, name) = if app.grid {
        (Icon::List, "Show as a list")
    } else {
        (Icon::Grid, "Show faces")
    };
    if ui.add(Button::only(icon, name)).clicked() {
        app.grid = !app.grid;
    }
    let hide = app.settings.general.hide_usernames;
    let name = if hide {
        "Show usernames"
    } else {
        "Hide usernames"
    };
    let mut eye = Button::only(Icon::EyeOff, name);
    if hide {
        eye = eye.kind(widgets::Kind::Normal);
    }
    if ui.add(eye).clicked() {
        app.editing.general.hide_usernames = !hide;
        app.commit_settings();
    }
    let add = if narrow {
        Button::only(Icon::Plus, "Add account").kind(widgets::Kind::Normal)
    } else {
        Button::new("Add account").icon(Icon::Plus)
    };
    let add = ui.add(add);
    egui::Popup::menu(&add).show(|ui| {
        ui.set_width(250.0);
        let item = Item::new("With Quick Log In").icon(Icon::Key).end("Ctrl N");
        if widgets::menu_item(ui, item).clicked() {
            app.open_add_account();
        }
        let item = Item::new("With a browser\u{2026}").icon(Icon::External);
        if widgets::menu_item(ui, item).clicked() {
            app.open_browser_sign_in(None);
        }
        let item = Item::new("With cookies\u{2026}").icon(Icon::Lock);
        if widgets::menu_item(ui, item).clicked() {
            app.open_cookie(None);
        }
        let item = Item::new("Import from the original app\u{2026}").icon(Icon::Download);
        if widgets::menu_item(ui, item).clicked() {
            app.open_import();
        }
    });
    if narrow {
        let info = Button::only(Icon::Info, "Account details").enabled(app.selection.len() > 0);
        if ui.add(info).clicked() {
            app.panel_open = !app.panel_open;
        }
    }
}

fn keys(app: &mut App, ctx: &egui::Context) {
    if app.tools.is_some() {
        return tools::keys(app, ctx);
    }
    let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
    if pressed(Modifiers::CTRL, Key::L)
        && let Some(id) = app.selection.only()
    {
        app.open_quick_login(id);
    }
    if pressed(Modifiers::NONE, Key::F2) && app.selection.len() > 0 {
        app.edit_alias();
    }
    if pressed(Modifiers::NONE, Key::F6) {
        app.zone = match app.zone {
            Zone::List => Zone::LaunchBar,
            Zone::LaunchBar if app.selection.len() > 0 => Zone::Panel,
            Zone::LaunchBar | Zone::Panel => Zone::List,
        };
        app.panel_open |= app.zone == Zone::Panel;
        app.focus_zone = true;
    }
    // The row menu is opened by the app, so egui does not count it.
    if app.row_menu || egui::Popup::is_any_open(ctx) {
        return;
    }
    // The rest must not take keys away from a text field.
    if ctx.text_edit_focused() {
        return;
    }
    // Shift+F10, or the menu key, which egui cannot see.
    if (pressed(Modifiers::SHIFT, Key::F10) || app.menu_key) && app.selection.len() > 0 {
        app.open_row_menu();
    }
    // Enter on a focused button presses that button instead.
    let free = app.row_focused || ctx.memory(|m| m.focused().is_none());
    if free && pressed(Modifiers::NONE, Key::Enter) {
        app.launch_selected();
    }
    if pressed(Modifiers::NONE, Key::Delete) {
        app.ask_remove();
    }
    if pressed(Modifiers::NONE, Key::Escape) {
        if app.panel_open {
            app.panel_open = false;
        } else {
            app.selection.clear();
            app.search.clear();
        }
    }
    let visible = app.visible();
    if pressed(Modifiers::CTRL, Key::A) {
        let mut open = visible.clone();
        open.retain(|&id| !app.is_protected(id));
        app.selection.all(&open);
    }
    for (key, down) in [(Key::ArrowDown, true), (Key::ArrowUp, false)] {
        // The most specific first: `NONE` also matches with Shift or Alt.
        if pressed(Modifiers::ALT, key) {
            app.move_selected(down);
        }
        for (modifiers, shift) in [(Modifiers::SHIFT, true), (Modifiers::NONE, false)] {
            if pressed(modifiers, key) {
                app.selection.step(down, shift, &visible);
                app.scroll_to_cursor = true;
            }
        }
    }
    // Ctrl+C reaches egui as a copy event, not as a key.
    if ctx.input(|i| i.events.contains(&egui::Event::Copy)) && app.selection.len() > 0 {
        app.copy(ctx, detail::Copy::Username);
    }
}

fn show(app: &mut App, ui: &mut Ui) {
    if app.tools.is_some() {
        return tools::show(app, ui);
    }
    let p = widgets::palette(ui);
    let narrow = app.narrow;
    if !narrow {
        egui::Panel::right("details")
            .exact_size(theme::SIDE_PANEL)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.background))
            .show(ui, |ui| {
                let edge = ui.max_rect();
                ui.painter()
                    .vline(edge.left() + 0.5, edge.y_range(), (1.0, p.border));
                detail::show(app, ui);
            });
    }
    app.toasts.foot = theme::LAUNCH_BAR;
    egui::Panel::bottom("launch bar")
        .exact_size(theme::LAUNCH_BAR)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.surface))
        .show(ui, |ui| launch_bar::show(app, ui));
    let area = ui.available_rect_before_wrap();
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| list::show(app, ui));
    app.panel_open &= narrow && app.selection.len() > 0;
    if app.panel_open {
        let width = theme::SIDE_PANEL.min(area.width());
        let rect = Rect::from_min_max(area.right_top() - vec2(width, 0.0), area.right_bottom());
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            // Keeps clicks from reaching the list underneath.
            ui.interact(rect, ui.scope_id().with("panel back"), Sense::CLICK);
            ui.painter().rect_filled(rect, 0, p.background);
            ui.painter()
                .vline(rect.left() + 0.5, rect.y_range(), (1.0, p.border));
            detail::show(app, ui);
        });
    }
}

impl App {
    /// F2, a double click or the menu: the alias field gets the keyboard.
    pub(crate) fn edit_alias(&mut self) {
        self.focus_alias = true;
        self.panel_tab = crate::app::PanelTab::Details;
        self.panel_open |= self.narrow;
    }

    pub(crate) fn open_row_menu(&mut self) {
        let chosen = self.selected();
        if !self.selection.cursor.is_some_and(|c| chosen.contains(&c))
            && let Some(&first) = chosen.first()
        {
            self.selection.cursor = Some(first);
        }
        self.row_menu = true;
        self.menu_focus = true;
        self.scroll_to_cursor = true;
    }
}
