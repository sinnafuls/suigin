//! Saved sessions: which accounts start together, where each goes and where
//! its window belongs. Changes are saved at once, like settings.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, vec2,
};
use ram_core::account::{GroupKey, JoinTarget};
use ram_core::groups::{JoinMode, pool_target};
use ram_core::instance::WindowRect;
use ram_core::settings::{Session, SessionEntry};
use ram_core::{AccountId, Explanation, LaunchError};
use ram_engine::{EngineError, Spread};
use ram_watch::layout;
use uuid::Uuid;

use super::groups::{id_select, mode_select};
use super::running::{
    cell, hover_text, queue_head, queue_header, queue_rows, row, row_button, who,
};
use super::{PageDef, settled};
use crate::account_list::group_names;
use crate::app::{App, Page};
use crate::background::update;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::launch::{Mode, fields_of, game_target, user_target};
use crate::theme::{self, Type};
use crate::widgets::{self, Button, Item, Tone, Width};
use crate::win;

pub(super) const PAGE: PageDef = PageDef {
    title: "Sessions",
    icon: Icon::Sessions,
    foot: false,
    count: |_| None,
    actions,
    keys: |_, _| {},
    show,
};

/// What the preview shows and "Arrange now" does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    Grid,
    Spread,
    #[default]
    Saved,
}

/// The text of the fields that edit one account's target.
pub(crate) struct TargetForm {
    pub account: AccountId,
    pub mode: Mode,
    pub game: String,
    pub server: String,
    pub user: String,
    pub error: Option<&'static str>,
}

impl TargetForm {
    fn new(account: AccountId, target: &JoinTarget) -> Self {
        let (game, server) = fields_of(target);
        let (mode, user) = match target {
            JoinTarget::FollowUser { user } => (Mode::Follow, user.to_string()),
            _ => (Mode::Game, String::new()),
        };
        Self {
            account,
            mode,
            game,
            server,
            user,
            error: None,
        }
    }

    /// The target the fields describe.
    fn target(&self) -> Result<JoinTarget, &'static str> {
        match self.mode {
            Mode::Follow => user_target(&self.user),
            Mode::Game => game_target(&self.game, &self.server)?.ok_or("Enter a game."),
        }
    }
}

/// The panel that picks accounts to add.
#[derive(Default)]
pub(crate) struct Adding {
    /// For accounts without a saved game of their own.
    pub game: String,
    pub chosen: HashSet<AccountId>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Sessions {
    /// As saved, or about to be.
    pub list: Vec<Session>,
    pub selected: Option<Uuid>,
    /// The selected session as the editor shows it.
    pub draft: Option<Session>,
    pub form: Option<TargetForm>,
    pub adding: Option<Adding>,
    /// The hotkey field waits for keys.
    pub recording: bool,
    pub hotkey_error: Option<Explanation>,
    pub layout: Layout,
    pub monitor: usize,
    /// What was started from here, to show its progress.
    pub started: HashMap<Uuid, Vec<AccountId>>,
}

impl Sessions {
    fn saved(&self, id: Uuid) -> Option<&Session> {
        self.list.iter().find(|s| s.id == id)
    }

    /// The other session that already uses `hotkey`.
    pub fn taken(&self, hotkey: &str, by_other_than: Uuid) -> Option<&Session> {
        self.list.iter().find(|s| {
            s.id != by_other_than
                && s.hotkey
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(hotkey))
        })
    }

    fn open(&mut self, id: Option<Uuid>) {
        self.selected = id;
        self.draft = id.and_then(|id| self.saved(id)).cloned();
        self.form = None;
        self.adding = None;
        self.recording = false;
        self.hotkey_error = None;
    }

    fn free_name(&self) -> String {
        (1..)
            .map(|n| format!("Session {n}"))
            .find(|name| !self.list.iter().any(|s| s.name == *name))
            .unwrap_or_default()
    }
}

/// The hotkey text for a press of `key`, such as `Ctrl+Alt+1`. `None` for a key
/// that cannot be one, or one that would take over ordinary typing.
pub(crate) fn hotkey_text(
    key: Key,
    physical: Option<Key>,
    modifiers: egui::Modifiers,
    windows: bool,
) -> Option<String> {
    let digit = |k: Key| k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_digit();
    let letter = |k: Key| k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_uppercase();
    let function = |k: Key| {
        k.name()
            .strip_prefix('F')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n))
    };
    // Shift turns digits into symbols, and other alphabets have no letters:
    // the key's place tells then.
    let key = match physical {
        Some(place) if digit(place) => place,
        Some(place) if !letter(key) && !function(key) && letter(place) => place,
        _ => key,
    };
    if !(digit(key) || letter(key) || function(key)) {
        return None;
    }
    let held = [
        (modifiers.ctrl, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (windows, "Win"),
    ];
    // Shift alone still types.
    if !(function(key) || modifiers.ctrl || modifiers.alt || windows) {
        return None;
    }
    let mut words: Vec<&str> = held.iter().filter(|h| h.0).map(|h| h.1).collect();
    words.push(key.name());
    Some(words.join("+"))
}

/// Where `rect` is, in words: the monitor and the part of it.
pub(crate) fn place_words(rect: WindowRect, monitors: &[WindowRect]) -> String {
    let Some((at, area, shown)) = on_monitor(rect, monitors) else {
        return format!("{}, {}", rect.x, rect.y);
    };
    let third = |start: i32, size: u32, from: i32, room: u32, names: [&'static str; 3]| {
        if u64::from(size) * 3 >= u64::from(room) * 2 {
            return "";
        }
        let centre = i64::from(start - from) + i64::from(size / 2);
        let part = (centre * 3 / i64::from(room.max(1))).clamp(0, 2);
        names[part as usize]
    };
    let x = third(
        shown.x,
        shown.width,
        area.x,
        area.width,
        ["left", "middle", "right"],
    );
    let y = third(
        shown.y,
        shown.height,
        area.y,
        area.height,
        ["top", "middle", "bottom"],
    );
    let words = match (y, x) {
        ("", "") => "full".to_owned(),
        ("", one) | (one, "") => one.to_owned(),
        ("middle", "middle") => "middle".to_owned(),
        (y, x) => format!("{y} {x}"),
    };
    format!("{}, {words}", at + 1)
}

/// The monitor a window would open on, and the window as it would be there.
fn on_monitor(
    rect: WindowRect,
    monitors: &[WindowRect],
) -> Option<(usize, WindowRect, WindowRect)> {
    let shown = layout::clamp(rect, monitors)?;
    let inside = |m: &WindowRect| {
        shown.x >= m.x
            && shown.y >= m.y
            && i64::from(shown.x) + i64::from(shown.width) <= i64::from(m.x) + i64::from(m.width)
            && i64::from(shown.y) + i64::from(shown.height) <= i64::from(m.y) + i64::from(m.height)
    };
    let at = monitors.iter().position(inside)?;
    Some((at, monitors[at], shown))
}

impl App {
    pub(crate) fn load_sessions(&mut self) {
        // A change on its way to the engine must not be undone here.
        if self
            .background
            .writing
            .load(std::sync::atomic::Ordering::SeqCst)
            > 0
        {
            return;
        }
        let Ok(list) = self.engine.sessions() else {
            return;
        };
        let state = &mut self.sessions;
        let unchanged = state.draft.as_ref() == state.selected.and_then(|id| state.saved(id));
        state.list = list;
        if state.selected.is_some_and(|id| state.saved(id).is_none()) {
            state.open(None);
        } else if unchanged {
            state.draft = state.selected.and_then(|id| state.saved(id)).cloned();
        }
    }

    pub(crate) fn select_session(&mut self, id: Uuid) {
        if self.sessions.selected != Some(id) {
            self.commit_session();
            self.sessions.open(Some(id));
        }
    }

    /// Saves what the editor changed.
    pub(crate) fn commit_session(&mut self) {
        let Some(draft) = &self.sessions.draft else {
            return;
        };
        let Some(saved) = self.sessions.list.iter_mut().find(|s| s.id == draft.id) else {
            return;
        };
        let mut session = draft.clone();
        session.name = match session.name.trim() {
            "" => saved.name.clone(),
            name => name.to_owned(),
        };
        if session == *saved {
            return;
        }
        saved.clone_from(&session);
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.save_session(session).await });
    }

    /// Adds `session`, saves it and opens it.
    fn add_session(&mut self, session: Session) {
        self.commit_session();
        self.sessions.list.push(session.clone());
        self.sessions.open(Some(session.id));
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.save_session(session).await });
    }

    pub(crate) fn new_session(&mut self) {
        self.add_session(Session {
            id: Uuid::new_v4(),
            name: self.sessions.free_name(),
            entries: Vec::new(),
            hotkey: None,
            pool: None,
            mode: Default::default(),
            rotation: Default::default(),
        });
    }

    /// A session of what is running now.
    pub(crate) fn session_of_running(&mut self) {
        let name = self.sessions.free_name();
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let made = engine.session_from_running(name).await;
            update(move |app| match made {
                Ok(session) if session.entries.is_empty() => app.warn(
                    "No session was made.",
                    "No running client has both a known account and a known game.",
                ),
                Ok(session) => {
                    if app.page != Page::Sessions {
                        app.open_page(Page::Sessions);
                    }
                    app.add_session(session);
                }
                Err(error) => app.report(&error),
            })
        });
    }

    pub(crate) fn delete_session(&mut self, id: Uuid) {
        self.sessions.list.retain(|s| s.id != id);
        self.sessions.started.remove(&id);
        if self.sessions.selected == Some(id) {
            self.sessions.open(None);
        }
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.remove_session(id).await });
    }

    pub(crate) fn start_session(&mut self, id: Uuid) {
        self.commit_session();
        let Some(session) = self.sessions.saved(id) else {
            return;
        };
        let jobs: Vec<(AccountId, JoinTarget)> = session
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.account(e.account).is_some())
            .filter_map(|(at, e)| Some((e.account, self.groups.data.session_target(session, at)?)))
            .collect();
        if jobs.is_empty() {
            self.warn("This session has no accounts.", "Add accounts to it first.");
            return;
        }
        self.running.will_launch(&jobs);
        let accounts: Vec<AccountId> = jobs.iter().map(|j| j.0).collect();
        let engine = Arc::clone(&self.engine);
        // Behind the save above, so that the engine starts what is shown.
        self.background.write(async move {
            let queued = engine.start_session(id);
            update(move |app| match queued {
                Ok(count) => {
                    if count == 0 {
                        app.info("Those accounts are already waiting to launch.");
                    }
                    app.sessions.started.insert(id, accounts);
                }
                Err(EngineError::Launch(LaunchError::NeedsMultiInstance)) => {
                    app.needs_multi_instance(accounts.len());
                }
                Err(error) => app.report(&error),
            })
        });
    }

    /// Takes the window positions of the draft's accounts that are running.
    fn use_current_positions(&mut self) {
        let Some(id) = self.sessions.selected else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.session_from_running(String::new()).await;
            update(move |app| {
                let found = match found {
                    Ok(found) => found,
                    Err(error) => return app.report(&error),
                };
                let Some(draft) = app.sessions.draft.as_mut().filter(|d| d.id == id) else {
                    return;
                };
                let mut taken = 0;
                for entry in &mut draft.entries {
                    let running = found.entries.iter().find(|e| e.account == entry.account);
                    if let Some(window) = running.and_then(|e| e.window) {
                        entry.window = Some(window);
                        taken += 1;
                    }
                }
                if taken == 0 {
                    app.warn(
                        "No window position was taken.",
                        "Start the session, arrange the windows, then try again.",
                    );
                } else {
                    app.sessions.layout = Layout::Saved;
                    app.commit_session();
                }
            })
        });
    }
}

fn actions(app: &mut App, ui: &mut Ui) {
    let from = Button::new("From running clients")
        .icon(Icon::Copy)
        .enabled(app.running.len() > 0);
    if ui.add(from).clicked() {
        app.session_of_running();
    }
    if ui
        .add(Button::new("New session").icon(Icon::Plus))
        .clicked()
    {
        app.new_session();
    }
}

fn show(app: &mut App, ui: &mut Ui) {
    if app.sessions.list.is_empty() {
        ui.add_space(64.0);
        ui.vertical_centered(|ui| {
            widgets::text(ui, "There are no sessions yet.");
            widgets::hint(
                ui,
                "A session starts several accounts together, each in its own game and window.",
            );
            if ui.add(Button::new("Create a session").primary()).clicked() {
                app.new_session();
            }
        });
        return;
    }
    if app.sessions.selected.is_none() {
        app.sessions.open(app.sessions.list.first().map(|s| s.id));
    }
    let p = widgets::palette(ui);
    let width = if app.narrow { 196.0 } else { 232.0 };
    egui::Panel::left("saved sessions")
        .resizable(false)
        .exact_size(width)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.background).inner_margin(8))
        .show(ui, |ui| {
            let edge = ui.clip_rect();
            ui.painter()
                .vline(edge.right() - 0.5, edge.y_range(), (1.0, p.border));
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical()
                .id_salt("session list")
                .auto_shrink(false)
                .show(ui, |ui| list(app, ui));
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("session", app.sessions.selected))
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(16, 14))
                        .show(ui, |ui| editor(app, ui));
                });
        });
    // A field being typed in is not saved yet; a blank name is put back.
    if settled(ui.ctx(), &app.dialog) {
        app.commit_session();
        let state = &mut app.sessions;
        if let Some(draft) = &mut state.draft
            && draft.name.trim().is_empty()
            && let Some(saved) = state.list.iter().find(|s| s.id == draft.id)
        {
            draft.name.clone_from(&saved.name);
        }
    }
}

/// How the last start of a session is going, when it is not all done.
fn progress(app: &App, id: Uuid) -> Option<(String, bool)> {
    use ram_core::LaunchStage;
    let accounts = app.sessions.started.get(&id)?;
    let stages: Vec<&LaunchStage> = accounts
        .iter()
        .filter_map(|a| app.running.stage_of(*a))
        .collect();
    let failed = stages
        .iter()
        .filter(|s| matches!(s, LaunchStage::Failed { .. }))
        .count();
    let waiting = stages.iter().any(|s| !s.is_final());
    if !waiting && failed == 0 {
        return None;
    }
    let started = stages
        .iter()
        .filter(|s| matches!(s, LaunchStage::Started { .. }))
        .count();
    let mut words = if waiting {
        format!("Starting {started} of {}", accounts.len())
    } else {
        format!("Started {started} of {}", accounts.len())
    };
    if failed > 0 {
        words.push_str(&format!(", {failed} failed"));
    }
    Some((words, failed > 0))
}

fn list(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    let mut select = None;
    let mut start = None;
    for session in &app.sessions.list {
        let Some(rect) = row(ui, 44.0) else {
            continue;
        };
        let on = app.sessions.selected == Some(session.id);
        let name_area = rect.with_max_x(rect.right() - theme::CONTROL - 8.0);
        let id = ui.scope_id().with(("session", session.id));
        let response = ui.interact(name_area, id, Sense::click());
        let count = session.entries.len();
        let mut under = if count == 1 {
            "1 account".to_owned()
        } else {
            format!("{count} accounts")
        };
        let mut tone = p.text3;
        if let Some((words, failed)) = progress(app, session.id) {
            under = words;
            if failed {
                tone = p.warning;
            }
        }
        let hotkey = session.hotkey.as_deref().unwrap_or("").replace('+', " ");
        let spoken = format!("Session {}, {under} {hotkey}", session.name);
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &spoken));
        if on || response.hovered() {
            let fill = if on { p.selected } else { p.hover };
            ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
        }
        widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        let (_, key) = widgets::line(
            ui.painter(),
            Pos2::new(name_area.right() - 2.0, rect.top() + 14.0),
            Align2::RIGHT_CENTER,
            name_area.width() * 0.5,
            &hotkey,
            Type::Secondary,
            p.text3,
        );
        widgets::line(
            ui.painter(),
            Pos2::new(rect.left() + 10.0, rect.top() + 14.0),
            Align2::LEFT_CENTER,
            key.left() - rect.left() - 16.0,
            &session.name,
            Type::Strong,
            p.text,
        );
        widgets::line(
            ui.painter(),
            Pos2::new(rect.left() + 10.0, rect.top() + 31.0),
            Align2::LEFT_CENTER,
            name_area.width() - 12.0,
            &under,
            Type::Secondary,
            tone,
        );
        if response.clicked() {
            select = Some(session.id);
        }
        let area = Rect::from_center_size(
            Pos2::new(rect.right() - 8.0 - theme::CONTROL / 2.0, rect.center().y),
            vec2(theme::CONTROL, theme::CONTROL),
        );
        let label = format!("Start {}", session.name);
        let play = Button::only(Icon::Play, &label).enabled(count > 0);
        if row_button(ui, area, play) {
            start = Some(session.id);
        }
    }
    if let Some(id) = select {
        app.select_session(id);
    }
    if let Some(id) = start {
        app.select_session(id);
        app.start_session(id);
    }
}

fn editor(app: &mut App, ui: &mut Ui) {
    // Taken out so that the parts below can use the rest of the app.
    let Some(mut draft) = app.sessions.draft.take() else {
        return;
    };
    ui.spacing_mut().item_spacing.y = 8.0;
    let asked = head(app, ui, &mut draft);
    let queued: Vec<AccountId> = app
        .sessions
        .started
        .get(&draft.id)
        .map(|all| {
            all.iter()
                .copied()
                .filter(|id| app.running.stage_of(*id).is_some())
                .collect()
        })
        .unwrap_or_default();
    if !queued.is_empty() {
        ui.add_space(8.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            queue_head(app, ui, "Starting", &queued, false);
            queue_header(ui);
            queue_rows(app, ui, &queued);
        });
    }
    ui.add_space(10.0);
    servers(app, ui, &mut draft);
    ui.add_space(10.0);
    accounts(app, ui, &mut draft);
    ui.add_space(10.0);
    let layout_asked = windows(app, ui, &mut draft);
    let id = draft.id;
    app.sessions.draft = Some(draft);
    // With the draft back in place.
    match asked {
        Some(Asked::Start) => app.start_session(id),
        Some(Asked::Delete) => app.dialog = Some(Dialog::DeleteSession(id)),
        None => {}
    }
    match layout_asked {
        Some(LayoutAct::Arrange(spread)) => app.arrange(spread),
        Some(LayoutAct::UseCurrent) => app.use_current_positions(),
        None => {}
    }
}

/// The server pool of the session and what happens to finished accounts.
fn servers(app: &App, ui: &mut Ui, draft: &mut Session) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        ui.label(Type::Body.text("Server pool"));
        let pools = app.groups.data.pools.iter();
        let choices: Vec<_> = pools.map(|p| (p.id, p.name.as_str())).collect();
        id_select(ui, "Server pool", &mut draft.pool, &choices);
        ui.label(Type::Body.text("Joining"));
        mode_select(ui, &mut draft.mode);
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let name = "Replace finished accounts";
        widgets::switch(ui, &mut draft.rotation.enabled, name);
        ui.label(Type::Body.text(name));
        if !draft.rotation.enabled {
            return;
        }
        ui.label(Type::Body.text("from"));
        let source = &mut draft.rotation.source_group;
        let own = "Their own group";
        let current = source
            .as_ref()
            .map_or_else(|| own.to_owned(), |g| GroupKey::parse(g).name);
        widgets::select(ui, "Replacements from", &current, Some(170.0), |ui| {
            if widgets::menu_item(ui, Item::new(own)).clicked() {
                *source = None;
            }
            for group in group_names(&app.accounts) {
                let words = GroupKey::parse(&group).name;
                if widgets::menu_item(ui, Item::new(&words)).clicked() {
                    *source = Some(group);
                }
            }
        });
    });
}

enum Asked {
    Start,
    Delete,
}

fn head(app: &mut App, ui: &mut Ui, draft: &mut Session) -> Option<Asked> {
    let mut asked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 8.0);
        let width = if app.narrow { 170.0 } else { 260.0 };
        ui.vertical(|ui| {
            ui.set_width(width);
            widgets::labelled(
                ui,
                "Name",
                egui::TextEdit::singleline(&mut draft.name)
                    .id_salt("session name")
                    .desired_width(width - 20.0),
            );
        });
        hotkey_field(app, ui, draft);
        ui.vertical(|ui| {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.add(Button::new("Delete").danger()).clicked() {
                    asked = Some(Asked::Delete);
                }
                let start = Button::new("Start session")
                    .icon(Icon::Play)
                    .primary()
                    .enabled(!draft.entries.is_empty());
                if ui.add(start).clicked() {
                    asked = Some(Asked::Start);
                }
            });
        });
    });
    if let Some(why) = &app.sessions.hotkey_error {
        let words = format!("{} {}", why.message, why.next_step);
        widgets::remark(ui, Icon::Error, Tone::Error, &words);
    } else if app.sessions.recording {
        widgets::hint(
            ui,
            "Press Ctrl, Alt or Win with a letter or digit, or a function key. \
             Esc cancels, Delete removes the hotkey.",
        );
    }
    asked
}

fn hotkey_field(app: &mut App, ui: &mut Ui, draft: &mut Session) {
    let p = widgets::palette(ui);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(Type::Secondary.text("Hotkey").color(p.text2));
        let (rect, response) = ui.allocate_exact_size(vec2(130.0, theme::CONTROL), Sense::click());
        let recording = app.sessions.recording;
        let shown = draft.hotkey.as_deref().map(|k| k.replace('+', " "));
        let (words, colour) = match (&shown, recording) {
            (_, true) => ("Press keys\u{2026}", p.text3),
            (Some(key), false) => (key.as_str(), p.text),
            (None, false) => ("None", p.text3),
        };
        let spoken = format!("Hotkey: {words}. Press to record a new one");
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
        let edge = if recording { p.accent } else { p.border };
        ui.painter().rect(
            rect,
            theme::RADIUS_CONTROL,
            p.background,
            Stroke::new(1.0, edge),
            StrokeKind::Inside,
        );
        widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
        widgets::line(
            ui.painter(),
            Pos2::new(rect.left() + 9.0, rect.center().y),
            Align2::LEFT_CENTER,
            rect.width() - 14.0,
            words,
            Type::Body,
            colour,
        );
        if response.clicked() && !recording {
            response.request_focus();
            app.sessions.recording = true;
            app.sessions.hotkey_error = None;
        } else if recording {
            record(app, ui, draft);
            if !response.has_focus() {
                app.sessions.recording = false;
            }
        }
    });
}

/// Reads the keys pressed while the hotkey field records.
fn record(app: &mut App, ui: &mut Ui, draft: &mut Session) {
    let mut pressed = Vec::new();
    ui.input_mut(|i| {
        let held = i.modifiers;
        i.events.retain(|event| {
            match event {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } => pressed.push((*key, *physical_key, *modifiers)),
                // Ctrl with C, X or V arrives as a clipboard event instead.
                egui::Event::Copy => pressed.push((Key::C, None, held)),
                egui::Event::Cut => pressed.push((Key::X, None, held)),
                egui::Event::Paste(_) => pressed.push((Key::V, None, held)),
                egui::Event::Text(_) => {}
                _ => return true,
            }
            false
        });
    });
    let windows = win::windows_key_down();
    for (key, physical, modifiers) in pressed {
        let plain = !(modifiers.ctrl || modifiers.alt || modifiers.shift || windows);
        match key {
            Key::Escape | Key::Tab => {}
            Key::Delete | Key::Backspace if plain => draft.hotkey = None,
            _ => {
                let Some(text) = hotkey_text(key, physical, modifiers, windows) else {
                    continue;
                };
                match app.sessions.taken(&text, draft.id) {
                    Some(other) => {
                        app.sessions.hotkey_error = Some(Explanation {
                            message: format!("{text} already starts {}.", other.name),
                            next_step: "Choose other keys, or change that session first."
                                .to_owned(),
                        });
                    }
                    None => draft.hotkey = Some(text),
                }
            }
        }
        app.sessions.recording = false;
        break;
    }
}

fn server_words(target: &JoinTarget) -> String {
    match target {
        JoinTarget::Place { .. } => "Any".to_owned(),
        JoinTarget::Server { job, .. } => {
            let job = job.to_string();
            format!("Server {}", job.get(..8).unwrap_or(&job))
        }
        JoinTarget::PrivateServer { .. } => "Private server".to_owned(),
        JoinTarget::FollowUser { .. } => "Follow user".to_owned(),
    }
}

fn accounts(app: &mut App, ui: &mut Ui, draft: &mut Session) {
    let p = widgets::palette(ui);
    ui.horizontal(|ui| {
        ui.label(Type::Strong.text("Accounts"));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let add = Button::new("Add accounts").icon(Icon::Plus).quiet();
            if ui.add(add).clicked() {
                app.sessions.adding = match app.sessions.adding {
                    Some(_) => None,
                    None => Some(Adding {
                        game: first_game(app, draft),
                        ..Adding::default()
                    }),
                };
            }
        });
    });
    adding(app, ui, draft);
    let columns = [
        ("", Width::Fixed(12.0), false),
        ("Account", Width::Share(1.3), false),
        ("Game", Width::Share(1.0), false),
        ("Server", Width::Share(0.9), false),
        ("Window", Width::Share(0.8), false),
        ("", Width::Fixed(68.0), false),
    ];
    let widths: Vec<Width> = columns.iter().map(|c| c.1).collect();
    let mut remove = None;
    let mut edit = None;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::table_header(ui, &columns);
            if draft.entries.is_empty() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    widgets::hint(ui, "No accounts yet. Use Add accounts.");
                });
                ui.add_space(8.0);
            }
            for (at, entry) in draft.entries.iter().enumerate() {
                let Some(rect) = row(ui, theme::TABLE_ROW) else {
                    continue;
                };
                let open = app
                    .sessions
                    .form
                    .as_ref()
                    .is_some_and(|f| f.account == entry.account);
                widgets::row_back(ui, rect, open, ui.rect_contains_pointer(rect));
                let cells = widgets::columns(rect, &widths);
                let pool = app.groups.data.pool(draft.pool);
                let pooled = pool_target(pool, draft.mode, at, entry.server)
                    .and_then(|target| pool?.servers.iter().find(|s| s.target == target))
                    .cloned();
                let game = match pooled.as_ref().map_or(&entry.target, |s| &s.target) {
                    JoinTarget::FollowUser { .. } => "Their game".to_owned(),
                    target => app.target_label(target),
                };
                let server = pooled.map_or_else(|| server_words(&entry.target), |s| s.name.clone());
                let window = entry
                    .window
                    .map_or_else(|| "Default".to_owned(), |w| place_words(w, &app.monitors));
                let name = app.name_of(entry.account);
                let spoken = format!("{name}, {game}, {server}, window {window}");
                let id = ui.scope_id().with(("entry", entry.account.0));
                let response = ui.interact(rect.with_max_x(cells[5].left()), id, Sense::click());
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, &spoken));
                who(app, ui, cells[1], Some(entry.account));
                cell(ui, cells[2], &game, false, p.text2);
                cell(ui, cells[3], &server, false, p.text2);
                cell(ui, cells[4], &window, false, p.text2);
                if response.clicked() {
                    edit = Some(at);
                }
                let button = |from_right: f32| {
                    Rect::from_min_size(
                        Pos2::new(
                            cells[5].right() - from_right * theme::CONTROL - 6.0,
                            rect.center().y - theme::CONTROL / 2.0,
                        ),
                        vec2(theme::CONTROL, theme::CONTROL),
                    )
                };
                let label = format!("Edit {name}");
                if row_button(ui, button(2.0), Button::only(Icon::More, &label)) {
                    edit = Some(at);
                }
                let label = format!("Remove {name} from session");
                if row_button(ui, button(1.0), Button::only(Icon::Close, &label)) {
                    remove = Some(at);
                }
            }
        });
    if let Some(at) = edit {
        let entry = &draft.entries[at];
        app.sessions.form = match &app.sessions.form {
            Some(form) if form.account == entry.account => None,
            _ => Some(TargetForm::new(entry.account, &entry.target)),
        };
    }
    if let Some(at) = remove {
        draft.entries.remove(at);
    }
    entry_editor(app, ui, draft);
}

/// The game to suggest for added accounts.
fn first_game(app: &App, draft: &Session) -> String {
    let from_session = draft.entries.iter().find_map(|e| match &e.target {
        JoinTarget::Place { place }
        | JoinTarget::Server { place, .. }
        | JoinTarget::PrivateServer { place, .. } => Some(*place),
        JoinTarget::FollowUser { .. } => None,
    });
    from_session
        .or_else(|| app.recent.first().map(|g| g.place))
        .map_or_else(String::new, |place| place.to_string())
}

fn adding(app: &mut App, ui: &mut Ui, draft: &mut Session) {
    let Some(mut adding) = app.sessions.adding.take() else {
        return;
    };
    let p = widgets::palette(ui);
    let free: Vec<AccountId> = app
        .accounts
        .iter()
        .map(|a| a.id)
        .filter(|id| !draft.entries.iter().any(|e| e.account == *id))
        .collect();
    let mut keep = true;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if free.is_empty() {
                widgets::hint(ui, "Every account is already in this session.");
                return;
            }
            widgets::labelled(
                ui,
                "Game for accounts without a saved game",
                egui::TextEdit::singleline(&mut adding.game)
                    .hint_text("Place ID or game link")
                    .desired_width(260.0),
            );
            egui::ScrollArea::vertical()
                .id_salt("add to session")
                .max_height(160.0)
                .show_rows(ui, 20.0, free.len(), |ui, shown| {
                    for &id in &free[shown] {
                        let mut on = adding.chosen.contains(&id);
                        if widgets::checkbox(ui, &mut on, &app.name_of(id)).changed() {
                            if on {
                                adding.chosen.insert(id);
                            } else {
                                adding.chosen.remove(&id);
                            }
                        }
                    }
                });
            if let Some(why) = &adding.error {
                widgets::remark(ui, Icon::Error, Tone::Error, why);
            }
            ui.horizontal(|ui| {
                let words = format!("Add {} selected", adding.chosen.len());
                let add = Button::new(&words)
                    .primary()
                    .enabled(!adding.chosen.is_empty());
                if ui.add(add).clicked() {
                    match added(app, &adding, &free) {
                        Ok(entries) => {
                            draft.entries.extend(entries);
                            keep = false;
                        }
                        Err(why) => adding.error = Some(why),
                    }
                }
                if ui.add(Button::new("Cancel")).clicked() {
                    keep = false;
                }
            });
        });
    if keep {
        app.sessions.adding = Some(adding);
    }
}

/// The entries for the chosen accounts, in list order.
fn added(app: &App, adding: &Adding, free: &[AccountId]) -> Result<Vec<SessionEntry>, String> {
    let shared = game_target(&adding.game, "")?;
    free.iter()
        .filter(|id| adding.chosen.contains(id))
        .map(|&id| {
            let saved = app.account(id).and_then(|a| a.saved_target.clone());
            let target = saved.or_else(|| shared.clone()).ok_or_else(|| {
                format!("{} has no saved game. Enter one above.", app.name_of(id))
            })?;
            Ok(SessionEntry {
                account: id,
                target,
                window: None,
                server: None,
            })
        })
        .collect()
}

/// The fields of the account whose row is open.
fn entry_editor(app: &mut App, ui: &mut Ui, draft: &mut Session) {
    let Some(mut form) = app.sessions.form.take() else {
        return;
    };
    let (draft_pool, assigned) = (draft.pool, draft.mode == JoinMode::Assigned);
    let Some(entry) = draft.entries.iter_mut().find(|e| e.account == form.account) else {
        return;
    };
    let p = widgets::palette(ui);
    let pool = app.groups.data.pool(draft_pool).filter(|_| assigned);
    let name = app.name_of(form.account);
    let hide = app.settings.general.hide_usernames;
    let mut done = false;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(Type::Strong.text(format!("Where {name} goes")));
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                widgets::select(ui, "Join", form.mode.name(), Some(120.0), |ui| {
                    for mode in Mode::ALL {
                        if widgets::menu_item(ui, Item::new(mode.name())).clicked() {
                            changed |= form.mode != mode;
                            form.mode = mode;
                        }
                    }
                });
                let field = |ui: &mut Ui, label: &str, text: &mut String, width: f32, hide| {
                    let edit = egui::TextEdit::singleline(text)
                        .hint_text(label)
                        .password(hide)
                        .desired_width(width);
                    let response = widgets::field(ui, edit);
                    response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, label));
                    response.changed()
                };
                match form.mode {
                    Mode::Follow => {
                        changed |=
                            field(ui, "User ID or profile link", &mut form.user, 200.0, hide);
                    }
                    Mode::Game => {
                        changed |= field(ui, "Place ID or game link", &mut form.game, 150.0, false);
                        let label = "Server ID or private server link";
                        changed |= field(ui, label, &mut form.server, 210.0, false);
                    }
                }
            });
            if changed {
                match form.target() {
                    Ok(target) => {
                        entry.target = target;
                        form.error = None;
                    }
                    Err(why) => form.error = Some(why),
                }
            }
            if let Some(why) = form.error {
                let words = format!("{why} The previous choice is kept until then.");
                widgets::remark(ui, Icon::Error, Tone::Error, &words);
            }
            if let Some(pool) = pool {
                ui.horizontal_wrapped(|ui| {
                    ui.label(Type::Body.text("Pool server").color(p.text2));
                    let choices: Vec<_> = pool
                        .servers
                        .iter()
                        .map(|s| (s.id, s.name.as_str()))
                        .collect();
                    id_select(ui, "Pool server", &mut entry.server, &choices);
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(Type::Body.text("Window").color(p.text2));
                match &mut entry.window {
                    Some(window) => {
                        let number = |ui: &mut Ui, label: &str, value: egui::DragValue<'_>| {
                            let id = ui.label(Type::Secondary.text(label).color(p.text3)).id;
                            ui.add(value).labelled_by(id);
                        };
                        number(ui, "Left", egui::DragValue::new(&mut window.x));
                        number(ui, "Top", egui::DragValue::new(&mut window.y));
                        let size = |v| egui::DragValue::new(v).range(100..=20_000);
                        number(ui, "Width", size(&mut window.width));
                        number(ui, "Height", size(&mut window.height));
                        if ui.add(Button::new("Use the default").quiet()).clicked() {
                            entry.window = None;
                        }
                    }
                    None => {
                        ui.label(
                            Type::Body
                                .text("The one saved with the account")
                                .color(p.text3),
                        );
                        if let Some(area) = app.monitors.first()
                            && ui.add(Button::new("Set a position").quiet()).clicked()
                        {
                            entry.window = Some(layout::grid(*area, 4)[0]);
                        }
                    }
                }
            });
            if ui.add(Button::new("Done")).clicked() {
                done = true;
            }
        });
    if !done {
        app.sessions.form = Some(form);
    }
}

enum LayoutAct {
    Arrange(Spread),
    UseCurrent,
}

fn windows(app: &mut App, ui: &mut Ui, draft: &mut Session) -> Option<LayoutAct> {
    let mut act = None;
    let monitors = app.monitors.clone();
    app.sessions.monitor = app.sessions.monitor.min(monitors.len().saturating_sub(1));
    let chosen = app.sessions.layout;
    let spread = match chosen {
        Layout::Grid => Some(Spread::Monitor(app.sessions.monitor)),
        Layout::Spread => Some(Spread::All),
        Layout::Saved => None,
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(Type::Strong.text("Window layout"));
        for (value, name) in [
            (Layout::Grid, "Grid"),
            (Layout::Spread, "Spread"),
            (Layout::Saved, "Saved positions"),
        ] {
            let on = chosen == value;
            let mut button = Button::new(name).quiet();
            if on {
                button = Button::new(name).icon(Icon::Check);
            }
            let response = ui.add(button);
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
            if response.clicked() {
                app.sessions.layout = value;
            }
        }
        if chosen == Layout::Grid && monitors.len() > 1 {
            let current = format!("Monitor {}", app.sessions.monitor + 1);
            widgets::select(ui, "Monitor of the grid", &current, None, |ui| {
                for at in 0..monitors.len() {
                    let words = format!("Monitor {}", at + 1);
                    if widgets::menu_item(ui, Item::new(&words)).clicked() {
                        app.sessions.monitor = at;
                    }
                }
            });
        }
    });
    // Where each entry's window would be.
    let tiles: Vec<Option<WindowRect>> = match spread {
        Some(spread) => layout::arrange(&monitors, draft.entries.len(), spread)
            .into_iter()
            .map(Some)
            .collect(),
        None => draft
            .entries
            .iter()
            .map(|e| e.window.or_else(|| app.account(e.account)?.window))
            .collect(),
    };
    ui.horizontal_wrapped(|ui| match spread {
        Some(spread) => {
            let save = Button::new("Save to this session")
                .enabled(!draft.entries.is_empty() && !monitors.is_empty());
            if ui.add(save).clicked() {
                for (entry, tile) in draft.entries.iter_mut().zip(&tiles) {
                    entry.window = *tile;
                }
                app.sessions.layout = Layout::Saved;
            }
            let now = Button::new("Arrange now")
                .icon(Icon::Grid)
                .enabled(app.running.len() > 0);
            if ui.add(now).clicked() {
                act = Some(LayoutAct::Arrange(spread));
            }
        }
        None => {
            let current = Button::new("Use current positions").enabled(app.running.len() > 0);
            if ui.add(current).clicked() {
                act = Some(LayoutAct::UseCurrent);
            }
        }
    });
    widgets::hint(
        ui,
        match spread {
            Some(_) => {
                "Arrange now moves the windows of all running clients, not only this session's."
            }
            None => "Each window opens where it is shown here when the session starts.",
        },
    );
    if monitors.is_empty() {
        widgets::hint(ui, "The monitors of this PC could not be read.");
        return act;
    }
    preview(app, ui, draft, &monitors, &tiles);
    act
}

fn preview(
    app: &mut App,
    ui: &mut Ui,
    draft: &Session,
    monitors: &[WindowRect],
    tiles: &[Option<WindowRect>],
) {
    let p = widgets::palette(ui);
    let mut edit = None;
    let gap = 12.0;
    let all = ui.available_width().min(620.0);
    let count = monitors.len() as f32;
    let width = ((all - gap * (count - 1.0)) / count).clamp(120.0, 420.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for (at, monitor) in monitors.iter().enumerate() {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let scale = width / monitor.width.max(1) as f32;
                let size = vec2(width, monitor.height as f32 * scale);
                let (screen, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect(
                    screen,
                    theme::RADIUS_CONTROL,
                    p.surface,
                    Stroke::new(1.0, p.border),
                    StrokeKind::Inside,
                );
                for (entry, tile) in draft.entries.iter().zip(tiles) {
                    let Some((home, area, shown)) =
                        tile.and_then(|tile| on_monitor(tile, monitors))
                    else {
                        continue;
                    };
                    if home != at {
                        continue;
                    }
                    let min = screen.min
                        + vec2((shown.x - area.x) as f32, (shown.y - area.y) as f32) * scale;
                    let rect = Rect::from_min_size(
                        min,
                        vec2(shown.width as f32, shown.height as f32) * scale,
                    )
                    .shrink(1.5);
                    let name = app.name_of(entry.account);
                    let id = ui.scope_id().with(("tile", entry.account.0));
                    let response = ui.interact(rect, id, Sense::click());
                    let label = format!("Window of {name}");
                    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
                    let fill = if response.hovered() {
                        p.selected
                    } else {
                        p.raised
                    };
                    ui.painter().rect(
                        rect,
                        theme::RADIUS_CHECKBOX,
                        fill,
                        Stroke::new(1.0, p.border),
                        StrokeKind::Inside,
                    );
                    widgets::focus_ring(ui, &response, theme::RADIUS_CHECKBOX);
                    let (cut, _) = widgets::line(
                        ui.painter(),
                        rect.center(),
                        Align2::CENTER_CENTER,
                        rect.width() - 6.0,
                        &name,
                        Type::Secondary,
                        p.text2,
                    );
                    if cut {
                        hover_text(ui, rect, &name);
                    }
                    if response.clicked() {
                        edit = Some((entry.account, entry.target.clone()));
                    }
                }
                let words = format!("Monitor {}, {} x {}", at + 1, monitor.width, monitor.height);
                widgets::hint(ui, &words);
            });
        }
    });
    let hidden = tiles.iter().filter(|t| t.is_none()).count();
    if hidden > 0 {
        ui.horizontal(|ui| {
            icons::paint(
                ui.painter(),
                Icon::Info,
                ui.cursor().min + vec2(7.0, 8.0),
                14.0,
                p.text3,
            );
            ui.add_space(18.0);
            let words = format!("{hidden} without a saved position open where Roblox puts them.");
            widgets::hint(ui, &words);
        });
    }
    if let Some((account, target)) = edit {
        app.sessions.form = Some(TargetForm::new(account, &target));
    }
}
