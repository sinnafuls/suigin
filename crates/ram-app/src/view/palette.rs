//! The command palette: Ctrl+K and the search box of the sidebar.

use eframe::egui::{self, Align2, Key, Modifiers, Sense, Ui, WidgetInfo, accesskit::Role, vec2};
use ram_core::account::{GroupKey, JoinTarget};
use ram_core::roblox::PresenceKind;
use ram_core::{Account, AccountId};

use crate::app::{App, Tab};
use crate::browser;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::theme::{self, Type};
use crate::view::Page;
use crate::view::settings::search;
use crate::widgets;

/// Matches shown of one kind.
const MOST: usize = 5;
const ROW: f32 = 34.0;

#[derive(Default)]
pub(crate) struct PaletteState {
    pub query: String,
    cursor: usize,
    moved: bool,
}

#[derive(Clone)]
pub(crate) enum Choice {
    Account(AccountId),
    Group(String),
    Game(JoinTarget),
    Page(Page),
    Action(&'static Action),
    Setting(&'static search::Entry),
}

/// Something the app can do. Those that destroy open their confirmation.
pub(crate) struct Action {
    name: &'static str,
    icon: Icon,
    enabled: fn(&App) -> bool,
    run: fn(&mut App),
}

fn always(_: &App) -> bool {
    true
}

fn some_selected(app: &App) -> bool {
    app.selection.len() > 0
}

fn one_selected(app: &App) -> bool {
    app.selection.only().is_some()
}

static ACTIONS: [Action; 17] = [
    Action {
        name: "Add account with Quick Log In",
        icon: Icon::Plus,
        enabled: always,
        run: App::open_add_account,
    },
    Action {
        name: "Sign in with a browser",
        icon: Icon::External,
        enabled: always,
        run: |app| app.open_browser_sign_in(None),
    },
    Action {
        name: "Paste cookies",
        icon: Icon::Copy,
        enabled: always,
        run: |app| app.open_cookie(None),
    },
    Action {
        name: "Import from the original app",
        icon: Icon::Download,
        enabled: always,
        run: App::open_import,
    },
    Action {
        name: "Export selected accounts\u{2026}",
        icon: Icon::Download,
        enabled: some_selected,
        run: App::open_export,
    },
    Action {
        name: "Import an account export\u{2026}",
        icon: Icon::Download,
        enabled: always,
        run: App::open_export_import,
    },
    Action {
        name: "Launch selected accounts",
        icon: Icon::Play,
        enabled: some_selected,
        run: App::launch_selected,
    },
    Action {
        name: "Quick Log In for the selected account",
        icon: Icon::Key,
        enabled: one_selected,
        run: |app| {
            if let Some(id) = app.selection.only() {
                app.open_quick_login(id);
            }
        },
    },
    Action {
        name: "Open browser for the selected account",
        icon: Icon::External,
        enabled: one_selected,
        run: |app| {
            if let Some(id) = app.selection.only() {
                app.open_browser(id, browser::HOME);
            }
        },
    },
    Action {
        name: "Check sign-in of selected accounts",
        icon: Icon::OkCircle,
        enabled: some_selected,
        run: |app| app.check_health(app.selected()),
    },
    Action {
        name: "Edit selected\u{2026}",
        icon: Icon::List,
        enabled: |app| app.selection.len() > 1,
        run: App::open_batch_edit,
    },
    Action {
        name: "Check all sign-ins",
        icon: Icon::OkCircle,
        enabled: |app| !app.accounts.is_empty() && app.checking.is_none(),
        run: App::check_all,
    },
    Action {
        name: "Remove selected accounts\u{2026}",
        icon: Icon::Trash,
        enabled: some_selected,
        run: App::ask_remove,
    },
    Action {
        name: "Sort all accounts by name\u{2026}",
        icon: Icon::List,
        enabled: |app| app.accounts.len() > 1,
        run: |app| app.dialog = Some(Dialog::SortByName),
    },
    Action {
        name: "Edit the config",
        icon: Icon::Code,
        enabled: always,
        run: |app| app.open_settings(Tab::Config),
    },
    Action {
        name: "Hide or show usernames",
        icon: Icon::EyeOff,
        enabled: always,
        run: |app| {
            app.editing.general.hide_usernames = !app.settings.general.hide_usernames;
            app.commit_settings();
        },
    },
    Action {
        name: "Switch between list and faces",
        icon: Icon::Grid,
        enabled: always,
        run: |app| {
            app.grid = !app.grid;
            app.open_accounts();
        },
    },
];

struct Entry {
    choice: Choice,
    icon: Icon,
    name: String,
    note: String,
    end: String,
}

/// How far `text` is from what was typed: a part of it beats letters spread
/// through it, and earlier beats later. `None` when a letter is missing.
fn score(query: &str, text: &str) -> Option<usize> {
    let text = text.to_lowercase();
    if let Some(at) = text.find(query) {
        return Some(at);
    }
    let mut letters = text.chars();
    let mut skipped = 0;
    for wanted in query.chars().filter(|c| !c.is_whitespace()) {
        skipped += letters.position(|have| have == wanted)? + 1;
    }
    Some(1000 + skipped)
}

fn best<'a>(query: &str, texts: impl IntoIterator<Item = &'a str>) -> Option<usize> {
    texts.into_iter().filter_map(|t| score(query, t)).min()
}

/// The closest matches first, in their own order when nothing was typed.
fn closest(mut found: Vec<(usize, Entry)>, most: usize) -> impl Iterator<Item = Entry> {
    found.sort_by_key(|(score, _)| *score);
    found.into_iter().take(most).map(|(_, entry)| entry)
}

fn account_entry(app: &App, query: &str, at: usize, account: &Account) -> Option<(usize, Entry)> {
    let hide = app.settings.general.hide_usernames;
    let name = app.name_of(account.id);
    // Hidden names are neither shown nor matched.
    let score = if hide {
        score(query, &name)?
    } else {
        let known = [
            Some(name.as_str()),
            Some(account.username.as_str()),
            account.display_name.as_deref(),
        ];
        best(query, known.into_iter().flatten())?
    };
    let presence = match app.presence.get(&account.user_id).map(|p| p.kind) {
        _ if app.is_offline(at) => "offline",
        Some(PresenceKind::InGame) => "in a game",
        Some(PresenceKind::InStudio) => "in Studio",
        Some(PresenceKind::Online) => "online",
        _ => "",
    };
    let note = [
        (!hide && name != account.username).then_some(account.username.as_str()),
        (!presence.is_empty()).then_some(presence),
    ];
    let entry = Entry {
        choice: Choice::Account(account.id),
        icon: Icon::Account,
        note: note.into_iter().flatten().collect::<Vec<_>>().join(", "),
        name,
        end: String::new(),
    };
    Some((score, entry))
}

/// Everything that matches, under its heading.
fn results(app: &App, query: &str) -> Vec<(&'static str, Vec<Entry>)> {
    let query = query.trim().to_lowercase();
    let query = query.as_str();

    let accounts = app
        .accounts
        .iter()
        .enumerate()
        .filter_map(|(at, account)| account_entry(app, query, at, account))
        .collect();

    let groups = app
        .all_groups()
        .into_iter()
        .filter_map(|group| {
            let entry = Entry {
                icon: Icon::User,
                note: format!("{} accounts", app.members_of(&group).len()),
                end: app
                    .groups
                    .data
                    .config(&group)
                    .and_then(|c| c.hotkey.clone())
                    .unwrap_or_default(),
                name: format!("Launch group {}", GroupKey::parse(&group).name),
                choice: Choice::Group(group),
            };
            Some((score(query, &entry.name)?, entry))
        })
        .collect();

    let game = |name: String, note: &str, icon, target| {
        let entry = Entry {
            choice: Choice::Game(target),
            icon,
            name,
            note: note.to_owned(),
            end: String::new(),
        };
        Some((score(query, &entry.name)?, entry))
    };
    let favourites = app
        .favourites
        .iter()
        .filter_map(|f| game(f.name.clone(), "Favorite", Icon::Star, f.target.clone()));
    let recent = app.recent.iter().filter_map(|r| {
        let name = if r.name.is_empty() {
            r.place.to_string()
        } else {
            r.name.clone()
        };
        let target = JoinTarget::Place { place: r.place };
        game(name, "Recent", Icon::Clock, target)
    });
    let games = favourites.chain(recent).collect();

    let pages = Page::ALL
        .into_iter()
        .filter(|page| page.offered(app))
        .filter_map(|page| {
            let def = page.def();
            let entry = Entry {
                choice: Choice::Page(page),
                icon: def.icon,
                name: format!("Go to {}", def.title),
                note: String::new(),
                end: String::new(),
            };
            Some((score(query, &entry.name)?, entry))
        });
    let actions = ACTIONS
        .iter()
        .filter(|action| (action.enabled)(app))
        .filter_map(|action| {
            let entry = Entry {
                choice: Choice::Action(action),
                icon: action.icon,
                name: action.name.to_owned(),
                note: String::new(),
                end: String::new(),
            };
            Some((score(query, &entry.name)?, entry))
        });
    let actions = actions.chain(pages).collect();

    // As listed here, "settings: fps" finds what "fps" does.
    let wanted = query.strip_prefix("settings:").unwrap_or(query);
    let settings = search::find(wanted)
        .into_iter()
        .take(MOST)
        .map(|found| Entry {
            choice: Choice::Setting(found),
            icon: Icon::Settings,
            name: format!("Settings: {}", found.label),
            note: search::tab_name(found.tab).to_owned(),
            end: String::new(),
        });

    [
        ("Accounts", closest(accounts, MOST).collect::<Vec<_>>()),
        ("Groups", closest(groups, MOST).collect()),
        ("Games", closest(games, MOST).collect()),
        ("Actions", closest(actions, usize::MAX).collect()),
        ("Settings", settings.collect()),
    ]
    .into_iter()
    .filter(|(_, entries)| !entries.is_empty())
    .collect()
}

fn row(ui: &mut Ui, entry: &Entry, on: bool) -> egui::Response {
    let p = widgets::palette(ui);
    let size = vec2(ui.available_width(), ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &entry.name));
    if on || response.hovered() {
        let fill = if on { p.selected } else { p.hover };
        ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
    }
    let y = rect.center().y;
    let at = egui::pos2(rect.left() + 18.0, y);
    icons::paint(ui.painter(), entry.icon, at, theme::ICON, p.text2);
    let end = ui.painter().text(
        egui::pos2(rect.right() - 10.0, y),
        Align2::RIGHT_CENTER,
        &entry.end,
        Type::Secondary.font(),
        p.text3,
    );
    let name = ui
        .painter()
        .layout_no_wrap(entry.name.clone(), Type::Strong.font(), p.text);
    let room = (end.left() - rect.left() - 44.0).max(0.0);
    let taken = name.size().x.min(room);
    widgets::line(
        ui.painter(),
        egui::pos2(rect.left() + 36.0, y),
        Align2::LEFT_CENTER,
        room,
        &entry.name,
        Type::Strong,
        p.text,
    );
    if room - taken > 30.0 {
        widgets::line(
            ui.painter(),
            egui::pos2(rect.left() + 46.0 + taken, y),
            Align2::LEFT_CENTER,
            room - taken - 10.0,
            &entry.note,
            Type::Body,
            p.text3,
        );
    }
    response
}

/// The content of the dialog. Returns what was chosen.
pub(super) fn show(app: &App, ui: &mut Ui, state: &mut PaletteState) -> Option<Choice> {
    let pressed = |ui: &Ui, key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    // Before the field, which would use them.
    let down = pressed(ui, Key::ArrowDown);
    let up = pressed(ui, Key::ArrowUp);
    let enter = pressed(ui, Key::Enter);

    let edit = egui::TextEdit::singleline(&mut state.query)
        .hint_text("Search accounts, games, groups and actions")
        .desired_width(f32::INFINITY);
    let field = widgets::field(ui, edit);
    field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search everything"));
    field.request_focus();
    if field.changed() {
        state.cursor = 0;
        state.moved = true;
    }

    let groups = results(app, &state.query);
    let count: usize = groups.iter().map(|(_, entries)| entries.len()).sum();
    if count == 0 {
        widgets::hint(ui, "Nothing matches.");
        return None;
    }
    if down {
        state.cursor = (state.cursor + 1) % count;
    }
    if up {
        state.cursor = (state.cursor + count - 1) % count;
    }
    state.cursor = state.cursor.min(count - 1);
    let follow = std::mem::take(&mut state.moved) || up || down;

    let mut chosen = None;
    let height = (ui.ctx().content_rect().height() - 160.0).clamp(120.0, 420.0);
    egui::ScrollArea::vertical()
        .id_salt("palette results")
        .max_height(height)
        .min_scrolled_height(height)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut at = 0;
            for (title, entries) in &groups {
                ui.add_space(8.0);
                widgets::hint(ui, title);
                ui.add_space(2.0);
                for entry in entries {
                    let on = at == state.cursor;
                    let response = row(ui, entry, on);
                    if on && follow {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() || (on && enter) {
                        chosen = Some(entry.choice.clone());
                    }
                    at += 1;
                }
            }
        });
    chosen
}

impl App {
    pub(crate) fn open_palette(&mut self) {
        self.row_menu = false;
        self.dialog = Some(Dialog::Palette(PaletteState::default()));
    }

    pub(super) fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Account(id) => {
                self.open_accounts();
                self.search.clear();
                self.selection.set(id);
                self.scroll_to_cursor = true;
            }
            Choice::Group(group) => self.launch_group(group),
            Choice::Game(target) => {
                self.open_accounts();
                self.pick_game(&target);
            }
            Choice::Page(page) => self.open_page(page),
            Choice::Action(action) => (action.run)(self),
            Choice::Setting(entry) => self.show_setting(entry),
        }
    }
}
