//! The running clients and the launch queue.
//!
//! `App::instances` is keyed by account and `App::stages` drops what finished,
//! so this page keeps its own record of both.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, Align2, Pos2, Rect, Sense, Ui, WidgetInfo, accesskit::Role, vec2};
use ram_core::instance::{ConnectionState, InstanceSnapshot, ProcessKey, RelaunchStatus};
use ram_core::roblox::PresenceKind;
use ram_core::{AccountId, Event, JoinTarget, LaunchError, LaunchStage, PlaceId, SessionHealth};
use ram_engine::{Engine, EngineError, Spread};
use time::OffsetDateTime;

use crate::app::{App, Page};
use crate::background::update;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::theme::{self, Type};
use crate::view::{PageDef, history};
use crate::widgets::{self, Button, Status, Tone, Width};

pub(super) const PAGE: PageDef = PageDef {
    title: "Running",
    icon: Icon::Running,
    foot: false,
    count: |app| Some(app.running.clients.len()),
    actions,
    keys: |_, _| {},
    show,
};

const ROW: f32 = 34.0;
const PAD: f32 = 16.0;

struct Job {
    account: AccountId,
    stage: LaunchStage,
}

#[derive(Default)]
pub(crate) struct Running {
    clients: HashMap<ProcessKey, InstanceSnapshot>,
    /// The last client of each account, to show one that is gone and waiting
    /// for a relaunch.
    seen: HashMap<AccountId, InstanceSnapshot>,
    relaunches: HashMap<AccountId, RelaunchStatus>,
    queue: Vec<Job>,
    /// Where queued accounts were sent. Launch events do not say.
    targets: HashMap<AccountId, JoinTarget>,
    paused: bool,
    /// Names looked up here; `None` while unknown.
    names: HashMap<PlaceId, Option<String>>,
}

/// One line of the client table.
enum Line {
    Live(ProcessKey),
    /// Its client is gone and a relaunch is pending or was given up.
    Lost(AccountId),
}

#[derive(Default, PartialEq, Eq, Debug)]
pub(crate) struct Totals {
    pub running: usize,
    pub disconnected: usize,
    /// Will not get back into a game by itself.
    pub attention: usize,
}

impl Running {
    /// How many of the running clients are of a protected account.
    pub(crate) fn protected(&self, is: impl Fn(AccountId) -> bool) -> usize {
        let accounts = self.clients.values().filter_map(|c| c.account);
        accounts.filter(|&id| is(id)).count()
    }

    pub fn on_event(&mut self, event: &Event) {
        match event {
            Event::Instance { instance } => {
                if let Some(account) = instance.account {
                    self.seen.insert(account, instance.clone());
                }
                self.clients.insert(instance.process, instance.clone());
            }
            Event::InstanceGone { process, .. } => {
                self.clients.remove(process);
            }
            Event::Relaunch { account, status } => match status {
                Some(status) => {
                    self.relaunches.insert(*account, status.clone());
                }
                None => {
                    self.relaunches.remove(account);
                }
            },
            Event::QueuePaused { paused } => self.paused = *paused,
            Event::Launch { account, stage } => self.on_stage(*account, stage.clone()),
            _ => {}
        }
    }

    fn on_stage(&mut self, account: AccountId, stage: LaunchStage) {
        // A new batch replaces one that ended without failures.
        let ended = |job: &Job| {
            matches!(
                job.stage,
                LaunchStage::Started { .. } | LaunchStage::Cancelled
            )
        };
        if stage == LaunchStage::Queued && self.queue.iter().all(ended) {
            self.queue.clear();
        }
        match self.queue.iter_mut().find(|job| job.account == account) {
            Some(job) => job.stage = stage,
            None => self.queue.push(Job { account, stage }),
        }
    }

    /// Call before launching, so that the queue can name the game.
    pub fn will_launch(&mut self, jobs: &[(AccountId, JoinTarget)]) {
        for (account, target) in jobs {
            // A second request for a waiting account is ignored by the engine.
            let waiting = self
                .queue
                .iter()
                .any(|job| job.account == *account && !job.stage.is_final());
            if !waiting {
                self.targets.insert(*account, target.clone());
            }
        }
    }

    pub fn stage_of(&self, account: AccountId) -> Option<&LaunchStage> {
        self.queue
            .iter()
            .find(|job| job.account == account)
            .map(|job| &job.stage)
    }

    pub fn len(&self) -> usize {
        self.clients.len()
    }

    fn lines(&self) -> Vec<Line> {
        let mut live: Vec<ProcessKey> = self.clients.keys().copied().collect();
        live.sort_by_key(|key| (key.started, key.pid));
        let mut lost: Vec<AccountId> = self
            .relaunches
            .keys()
            .copied()
            .filter(|id| !self.clients.values().any(|c| c.account == Some(*id)))
            .collect();
        lost.sort_by_key(|id| id.0);
        live.into_iter()
            .map(Line::Live)
            .chain(lost.into_iter().map(Line::Lost))
            .collect()
    }

    pub fn totals(&self) -> Totals {
        let mut totals = Totals {
            running: self.clients.len(),
            ..Totals::default()
        };
        for line in self.lines() {
            let account = match line {
                Line::Live(key) => {
                    let client = &self.clients[&key];
                    match client.connection {
                        ConnectionState::Disconnected { .. } => totals.disconnected += 1,
                        ConnectionState::Home => {}
                        _ => continue,
                    }
                    client.account
                }
                Line::Lost(account) => {
                    totals.disconnected += 1;
                    Some(account)
                }
            };
            let retrying = account.is_some_and(|id| {
                matches!(
                    self.relaunches.get(&id),
                    Some(RelaunchStatus::Waiting { .. })
                )
            });
            totals.attention += usize::from(!retrying);
        }
        totals
    }
}

impl App {
    /// What the engine already knows, for when events were missed.
    pub(crate) fn load_running(&mut self) {
        if let Ok(clients) = self.engine.instances() {
            self.running.clients.clear();
            for instance in clients {
                self.running.on_event(&Event::Instance { instance });
            }
        }
        if let Ok(relaunches) = self.engine.relaunches() {
            self.running.relaunches = relaunches.into_iter().collect();
        }
        if let Ok(stages) = self.engine.launch_stages() {
            for job in &mut self.running.queue {
                if let Some(stage) = stages.get(&job.account) {
                    job.stage = stage.clone();
                }
            }
            for (account, stage) in &stages {
                if !stage.is_final() && self.running.stage_of(*account).is_none() {
                    self.running.on_stage(*account, stage.clone());
                }
            }
            self.stages = stages.into_iter().filter(|s| !s.1.is_final()).collect();
        }
    }

    /// The name of a game, looked up once. The place ID until then.
    pub(crate) fn game_label(&mut self, place: PlaceId) -> String {
        if let Some(name) = self.game_name(place) {
            return name.to_owned();
        }
        match self.running.names.get(&place) {
            Some(Some(name)) => return name.clone(),
            Some(None) => {}
            None => {
                self.running.names.insert(place, None);
                let engine = Arc::clone(&self.engine);
                self.background.read(async move {
                    let found = engine.api().game(None, place).await;
                    update(move |app| {
                        // Without a name the place ID stays.
                        if let Ok(game) = found
                            && !game.name.is_empty()
                        {
                            app.running.names.insert(place, Some(game.name));
                        }
                    })
                });
            }
        }
        format!("Place {place}")
    }

    pub(crate) fn target_label(&mut self, target: &JoinTarget) -> String {
        match target {
            JoinTarget::Place { place }
            | JoinTarget::Server { place, .. }
            | JoinTarget::PrivateServer { place, .. } => self.game_label(*place),
            JoinTarget::FollowUser { .. } => "Following a user".to_owned(),
        }
    }

    /// A window or process call, which changes nothing saved.
    pub(crate) fn client_call<F>(&self, call: impl FnOnce(Arc<Engine>) -> F + Send + 'static)
    where
        F: Future<Output = Result<(), EngineError>> + Send + 'static,
    {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let done = call(engine).await;
            update(move |app| {
                if let Err(error) = done {
                    app.report(&error);
                }
            })
        });
    }

    pub(crate) fn arrange(&self, spread: Spread) {
        self.client_call(move |engine| async move { engine.arrange_windows(spread).await });
    }

    /// Leaves the clients of protected accounts open.
    pub(crate) fn close_all_clients(&self) {
        let open = |c: &&InstanceSnapshot| !c.account.is_some_and(|id| self.is_protected(id));
        let all = self.running.clients.values().filter(open);
        self.close_each(all.map(|c| c.process).collect());
    }

    pub(super) fn close_each(&self, all: Vec<ProcessKey>) {
        self.client_call(move |engine| async move {
            // One that stays open does not stop the others.
            let mut result = Ok(());
            for process in all {
                result = result.and(engine.close_client(process).await);
            }
            result
        });
    }

    fn relaunch(&mut self, account: AccountId) {
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let queued = engine.launch_again(account);
            update(move |app| match queued {
                Ok(0) => app.info("That account is already waiting to launch."),
                Ok(_) => {}
                Err(EngineError::Launch(LaunchError::NeedsMultiInstance)) => {
                    app.needs_multi_instance(1);
                }
                Err(error) => app.report(&error),
            })
        });
    }

    fn queue_call(&mut self, call: impl FnOnce(&Engine) -> Result<(), EngineError>) {
        // These only take the queue's lock.
        if let Err(error) = call(&self.engine) {
            self.report(&error);
        }
    }
}

fn actions(app: &mut App, ui: &mut Ui) {
    if app.history.open {
        history::actions(app, ui);
        return;
    }
    if ui.add(Button::new("History").icon(Icon::Running)).clicked() {
        app.history.open = true;
    }
    let any = app.running.len() > 0;
    let arrange = Button::new("Arrange windows").icon(Icon::Grid).enabled(any);
    if ui.add(arrange).clicked() {
        app.arrange(Spread::All);
    }
    let save = Button::new("Save as group").icon(Icon::Copy).enabled(any);
    if ui.add(save).clicked() {
        app.group_of_running();
    }
    let close = Button::new("Close all").danger().enabled(any);
    if ui.add(close).clicked() {
        app.dialog = Some(Dialog::CloseAll);
    }
}

fn show(app: &mut App, ui: &mut Ui) {
    if app.history.open {
        history::show(app, ui);
        return;
    }
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    queue_panel(app, ui);
    let lines = app.running.lines();
    if lines.is_empty() {
        ui.add_space(64.0);
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            widgets::text(ui, "No Roblox client is running.");
            widgets::hint(ui, "Launch accounts from the list, or launch a group.");
            if ui.add(Button::new("Go to Accounts")).clicked() {
                app.open_page(Page::Accounts);
            }
        });
        return;
    }
    summary(app, ui);
    let columns = client_columns(ui.available_width());
    widgets::table_header(ui, &columns);
    let widths: Vec<Width> = columns.iter().map(|c| c.1).collect();
    egui::ScrollArea::vertical()
        .id_salt("running")
        .auto_shrink(false)
        .show(ui, |ui| {
            for line in lines {
                if let Some(rect) = row(ui, ROW) {
                    client_row(app, ui, rect, &widths, &line);
                }
            }
        });
    // Times and countdowns move without events.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
}

fn summary(app: &App, ui: &mut Ui) {
    let totals = app.running.totals();
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 36.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(36.0);
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.add_space(PAD);
            let running = format!("{} running", totals.running);
            Status::new(Icon::Play, running, Tone::Success).show(ui);
            let lost = format!("{} disconnected", totals.disconnected);
            let tone = if totals.disconnected > 0 {
                Tone::Warning
            } else {
                Tone::Muted
            };
            Status::new(Icon::Warn, lost, tone).show(ui);
            let attention = format!("{} need attention", totals.attention);
            let tone = if totals.attention > 0 {
                Tone::Error
            } else {
                Tone::Muted
            };
            Status::new(Icon::Error, attention, tone).show(ui);
        },
    );
}

/// A row of a table: space is always taken, and the rect is given only when it
/// is near enough to be seen or reached with Tab.
pub(super) fn row(ui: &mut Ui, height: f32) -> Option<Rect> {
    let size = vec2(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.clip_rect()
        .expand(height * 2.0)
        .intersects(rect)
        .then_some(rect)
}

/// An icon button in a table row. Scrolls into view when Tab reaches it.
pub(super) fn row_button(ui: &mut Ui, rect: Rect, button: Button<'_>) -> bool {
    // `put` would move the cursor and pull the next row up.
    let response = ui.place(rect, button);
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response.clicked()
}

/// Text in a cell, with a tooltip when it does not fit.
pub(super) fn cell(ui: &mut Ui, rect: Rect, text: &str, right: bool, colour: egui::Color32) {
    let (at, anchor) = if right {
        (rect.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER)
    } else {
        (rect.left_center(), Align2::LEFT_CENTER)
    };
    let (cut, _) = widgets::line(
        ui.painter(),
        at,
        anchor,
        rect.width() - 8.0,
        text,
        Type::Body,
        colour,
    );
    if cut {
        hover_text(ui, rect, text);
    }
}

pub(super) fn hover_text(ui: &mut Ui, rect: Rect, text: &str) {
    let id = ui
        .scope_id()
        .with(("cell", rect.min.x as i32, rect.min.y as i32));
    ui.interact(rect, id, Sense::hover()).on_hover_text(text);
}

/// The picture and name of an account in a table. `None` is a client that
/// could not be matched to one.
pub(super) fn who(app: &App, ui: &mut Ui, rect: Rect, account: Option<AccountId>) {
    let p = widgets::palette(ui);
    let face = Rect::from_center_size(
        Pos2::new(rect.left() + 10.0, rect.center().y),
        vec2(20.0, 20.0),
    );
    let (name, username) = match account {
        Some(id) => {
            let found = app.account(id);
            let picture = found.and_then(|a| app.face(a.user_id));
            let name = app.name_of(id);
            widgets::face(ui, face, picture, &name, false, theme::RADIUS_CHECKBOX);
            let username = found
                .filter(|a| !a.alias.is_empty() && !app.settings.general.hide_usernames)
                .map(|a| a.username.clone());
            (name, username)
        }
        None => {
            ui.painter()
                .rect_filled(face, theme::RADIUS_CHECKBOX, p.raised);
            icons::paint(ui.painter(), Icon::Unknown, face.center(), 12.0, p.text3);
            ("Unknown account".to_owned(), None)
        }
    };
    let left = face.right() + 8.0;
    let room = rect.right() - left - 8.0;
    let (cut, painted) = widgets::line(
        ui.painter(),
        Pos2::new(left, rect.center().y),
        Align2::LEFT_CENTER,
        room,
        &name,
        Type::Strong,
        p.text,
    );
    let mut cut = cut;
    // Not worth a lone ellipsis.
    if let Some(username) = &username
        && rect.right() - painted.right() > 48.0
    {
        let left = painted.right() + 6.0;
        cut |= widgets::line(
            ui.painter(),
            Pos2::new(left, rect.center().y),
            Align2::LEFT_CENTER,
            rect.right() - left - 8.0,
            username,
            Type::Body,
            p.text3,
        )
        .0;
    }
    if cut {
        let full = username.map_or_else(|| name.clone(), |u| format!("{name} ({u})"));
        hover_text(ui, rect, &full);
    }
}

fn client_columns(width: f32) -> [(&'static str, Width, bool); 9] {
    let small = width < 900.0;
    let fixed = |wide: f32, narrow: f32| Width::Fixed(if small { narrow } else { wide });
    [
        ("", Width::Fixed(PAD), false),
        ("Account", Width::Share(1.4), false),
        ("Game", Width::Share(1.0), false),
        ("State", fixed(150.0, 124.0), false),
        ("In game", fixed(90.0, 72.0), true),
        ("Memory", fixed(76.0, 64.0), true),
        ("CPU", fixed(52.0, 44.0), true),
        ("Note", Width::Share(1.3), false),
        ("", Width::Fixed(120.0), false),
    ]
}

pub(super) fn state_of(connection: &ConnectionState) -> Status {
    match connection {
        ConnectionState::Starting => Status::new(Icon::Refresh, "Starting", Tone::Muted),
        ConnectionState::Joining => Status::new(Icon::Refresh, "Joining", Tone::Plain),
        ConnectionState::InGame => Status::new(Icon::Play, "In game", Tone::Success),
        ConnectionState::Disconnected { .. } => {
            Status::new(Icon::Warn, "Disconnected", Tone::Warning)
        }
        ConnectionState::Home => Status::new(Icon::Home, "At home screen", Tone::Warning),
        ConnectionState::Exited { crashed: true } => {
            Status::new(Icon::Error, "Crashed", Tone::Error)
        }
        ConnectionState::Exited { crashed: false } => {
            Status::new(Icon::Close, "Closed", Tone::Muted)
        }
    }
}

/// What a running client is doing: its window first, then what its log says.
fn client_state(client: &InstanceSnapshot) -> Status {
    if client.responding == Some(false) {
        Status::new(Icon::Warn, "Not responding", Tone::Error)
    } else if client.logged {
        state_of(&client.connection)
    } else {
        Status::new(Icon::Unknown, "No log yet", Tone::Muted)
    }
}

/// The line under the state: what the log says when the state does not, and
/// what Roblox says of the account. Neither is proof of the other.
fn second_line(client: Option<&InstanceSnapshot>, presence: Option<PresenceKind>) -> String {
    let mut parts = Vec::new();
    if let Some(client) = client.filter(|c| c.logged && c.responding == Some(false)) {
        parts.push(format!("Log: {}", state_of(&client.connection).words));
    }
    if let Some(presence) = presence {
        let words = match presence {
            PresenceKind::Offline => "offline",
            PresenceKind::Online => "online",
            PresenceKind::InGame => "in a game",
            PresenceKind::InStudio => "in Studio",
        };
        parts.push(format!("Roblox: {words}"));
    }
    parts.join(". ")
}

fn seconds_until(at: OffsetDateTime) -> i64 {
    // Rounded up, so that a countdown never sits at zero while waiting.
    let left = at - OffsetDateTime::now_utc();
    (left.whole_milliseconds().max(0) as i64 + 999) / 1000
}

fn countdown(seconds: i64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The last error and what happens about it.
pub(super) fn note(error: Option<&str>, relaunch: Option<&RelaunchStatus>) -> String {
    let relaunch = relaunch.map(|status| match status {
        RelaunchStatus::Waiting {
            attempt,
            limit,
            until,
        } => format!(
            "Attempt {attempt} of {limit} in {}",
            countdown(seconds_until(*until))
        ),
        RelaunchStatus::QuietHours => "Relaunch paused for quiet hours".to_owned(),
        RelaunchStatus::GaveUp { attempts } => {
            format!("Gave up after {attempts} attempts. Relaunch to try again")
        }
    });
    match (error, relaunch) {
        // What happens next first: it is what a narrow column must keep.
        (Some(error), Some(next)) => format!("{next}. {error}"),
        (Some(text), None) => text.to_owned(),
        (None, Some(text)) => text,
        (None, None) => String::new(),
    }
}

fn duration(since: OffsetDateTime) -> String {
    let minutes = (OffsetDateTime::now_utc() - since).whole_minutes().max(0);
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{} h {} min", minutes / 60, minutes % 60)
    }
}

fn memory(bytes: u64) -> String {
    let megabytes = bytes as f64 / f64::from(1 << 20);
    if megabytes >= 1000.0 {
        format!("{:.1} GB", megabytes / 1024.0)
    } else {
        format!("{megabytes:.0} MB")
    }
}

fn client_row(app: &mut App, ui: &mut Ui, rect: Rect, widths: &[Width], line: &Line) {
    let p = widgets::palette(ui);
    let hovered = ui.rect_contains_pointer(rect);
    widgets::row_back(ui, rect, false, hovered);
    let cells = widgets::columns(rect, widths);
    let (account, client) = match line {
        Line::Live(key) => {
            let client = app.running.clients.get(key).cloned();
            (client.as_ref().and_then(|c| c.account), client)
        }
        Line::Lost(id) => (Some(*id), app.running.seen.get(id).cloned()),
    };
    let live = matches!(line, Line::Live(_));
    let game = match client.as_ref().and_then(|c| c.place) {
        Some(place) => app.game_label(place),
        None => String::new(),
    };
    let state = match &client {
        Some(client) if live => client_state(client),
        Some(client) if matches!(client.connection, ConnectionState::Exited { .. }) => {
            state_of(&client.connection)
        }
        _ => Status::new(Icon::Close, "Not running", Tone::Warning),
    };
    // Empty while presence is off: nothing is asked for then.
    let presence = account
        .filter(|_| app.settings.general.show_presence)
        .and_then(|id| app.account(id))
        .and_then(|found| app.presence.get(&found.user_id))
        .map(|presence| presence.kind);
    let mut second = second_line(client.as_ref().filter(|_| live), presence);
    // What Suigin's own script reports, apart from the log and presence.
    let heartbeat = account
        .filter(|_| live && app.settings.scripts.heartbeat)
        .and_then(|id| app.scripts.status.accounts.get(&id))
        .map(|says| format!("Heartbeat: {}", says.heartbeat.words()));
    if let Some(heartbeat) = heartbeat {
        if !second.is_empty() {
            second.push_str(". ");
        }
        second.push_str(&heartbeat);
    }
    let relaunch = account.and_then(|id| app.running.relaunches.get(&id));
    let mut words = note(
        client.as_ref().and_then(|c| c.last_error.as_deref()),
        relaunch,
    );
    if words.is_empty() && account.is_none() {
        "Started outside this app".clone_into(&mut words);
    }
    let shown = client.as_ref().filter(|_| live);
    let joined = shown
        .filter(|c| c.connection == ConnectionState::InGame)
        .and_then(|c| c.joined_at)
        .map_or_else(String::new, duration);
    let used = shown.map_or_else(String::new, |c| memory(c.memory_bytes));
    let cpu = shown.map_or_else(String::new, |c| format!("{:.0} %", c.cpu_percent));

    let name = account.map_or_else(|| "Unknown account".to_owned(), |id| app.name_of(id));
    let spoken = [
        &name,
        &game,
        &state.words,
        &second,
        &joined,
        &used,
        &cpu,
        &words,
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .map(String::as_str)
    .collect::<Vec<_>>()
    .join(", ");
    let text_area = rect.with_max_x(cells[8].left());
    let id = ui.scope_id().with(("client", &spoken));
    ui.interact(text_area, id, Sense::hover())
        .widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));

    who(app, ui, cells[1], account);
    cell(ui, cells[2], &game, false, p.text2);
    if second.is_empty() {
        if state.paint(ui, cells[3]) {
            hover_text(ui, cells[3], &state.words);
        }
    } else {
        let half = rect.height() / 2.0;
        let top = cells[3].with_max_y(rect.center().y + 1.0);
        let bottom = Rect::from_min_size(
            Pos2::new(cells[3].left(), rect.center().y - 1.0),
            vec2(cells[3].width(), half),
        );
        let cut = state.paint(ui, top);
        let (more, _) = widgets::line(
            ui.painter(),
            bottom.left_center(),
            Align2::LEFT_CENTER,
            bottom.width() - 8.0,
            &second,
            Type::Secondary,
            p.text3,
        );
        if cut || more {
            hover_text(ui, cells[3], &format!("{}. {second}", state.words));
        }
    }
    cell(ui, cells[4], &joined, true, p.text2);
    cell(ui, cells[5], &used, true, p.text2);
    cell(ui, cells[6], &cpu, true, p.text2);
    cell(ui, cells[7], &words, false, p.text3);

    let button = |at: usize| {
        let min = Pos2::new(
            cells[8].left() + at as f32 * theme::CONTROL,
            rect.center().y - theme::CONTROL / 2.0,
        );
        Rect::from_min_size(min, vec2(theme::CONTROL, theme::CONTROL))
    };
    let whose = account.map_or_else(|| "the unknown client".to_owned(), |_| name.clone());
    if let Line::Live(key) = *line {
        let label = format!("Show the window of {whose}");
        if row_button(ui, button(0), Button::only(Icon::Focus, &label)) {
            app.client_call(move |engine| async move { engine.focus_client(key).await });
        }
        let label = format!("Minimise {whose}");
        if row_button(ui, button(1), Button::only(Icon::Min, &label)) {
            app.client_call(move |engine| async move { engine.minimise_client(key).await });
        }
    }
    // A client of unknown account cannot be launched again.
    if let Some(id) = account {
        let label = format!("Relaunch {name} now");
        if row_button(ui, button(2), Button::only(Icon::Refresh, &label)) {
            app.relaunch(id);
        }
    }
    if let Line::Live(key) = *line {
        let label = format!("Close {whose}");
        if row_button(ui, button(3), Button::only(Icon::Close, &label)) {
            app.client_call(move |engine| async move { engine.close_client(key).await });
        }
    }
}

// ------------------------------------------------------------- launch queue

const QUEUE_HEAD: f32 = 40.0;

fn queue_panel(app: &mut App, ui: &mut Ui) {
    let count = app.running.queue.len();
    if count == 0 && !app.running.paused {
        return;
    }
    let p = widgets::palette(ui);
    let wanted = QUEUE_HEAD + theme::TABLE_HEADER + count as f32 * theme::TABLE_ROW + 1.0;
    let most = (ui.available_height() * 0.5).max(QUEUE_HEAD + theme::TABLE_HEADER + ROW * 2.0);
    let height = wanted.min(most);
    app.toasts.foot = height;
    egui::Panel::bottom("launch queue")
        .exact_size(height)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            widgets::rule(ui);
            let accounts: Vec<AccountId> = app.running.queue.iter().map(|j| j.account).collect();
            queue_head(app, ui, "Launch queue", &accounts, true);
            queue_header(ui);
            egui::ScrollArea::vertical()
                .id_salt("queue")
                .auto_shrink(false)
                .show(ui, |ui| queue_rows(app, ui, &accounts));
        });
}

/// The title, progress and buttons above a queue table of `accounts`. With
/// `everything` the buttons act on the whole queue.
pub(super) fn queue_head(
    app: &mut App,
    ui: &mut Ui,
    title: &str,
    accounts: &[AccountId],
    everything: bool,
) {
    let p = widgets::palette(ui);
    let (mut started, mut failed, mut active) = (0, 0, 0);
    for stage in accounts.iter().filter_map(|id| app.running.stage_of(*id)) {
        match stage {
            LaunchStage::Started { .. } => started += 1,
            LaunchStage::Failed { .. } => failed += 1,
            LaunchStage::Cancelled => {}
            _ => active += 1,
        }
    }
    let mut words = format!("{started} of {} started", accounts.len());
    if failed > 0 {
        words.push_str(&format!(", {failed} failed"));
    }
    if app.running.paused {
        words.push_str(", paused");
    }
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), QUEUE_HEAD),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_height(QUEUE_HEAD);
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(if everything { PAD } else { 0.0 });
            ui.label(Type::Strong.text(title));
            ui.label(Type::Body.text(words).color(p.text3));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                // Right to left, so added last button first.
                if active == 0 && everything && ui.add(Button::new("Clear list").quiet()).clicked()
                {
                    app.running.queue.clear();
                }
                if active > 0 {
                    let cancel = Button::new("Cancel all").icon(Icon::Close).quiet();
                    if ui.add(cancel).clicked() {
                        if everything {
                            app.queue_call(Engine::cancel_all_launches);
                        } else {
                            for &id in accounts {
                                app.queue_call(|e| e.cancel_launch(id).map(drop));
                            }
                        }
                    }
                }
                if failed > 0 {
                    // The engine retries the whole queue, so say so on a part of it.
                    let words = if everything {
                        "Retry failed"
                    } else {
                        "Retry all failed"
                    };
                    let retry = Button::new(words).icon(Icon::Refresh).quiet();
                    if ui.add(retry).clicked() {
                        app.queue_call(|e| e.retry_failed_launches().map(drop));
                    }
                }
                if active > 0 || app.running.paused {
                    let (icon, name) = if app.running.paused {
                        (Icon::Play, "Resume")
                    } else {
                        (Icon::Pause, "Pause")
                    };
                    if ui.add(Button::new(name).icon(icon).quiet()).clicked() {
                        let pause = !app.running.paused;
                        app.queue_call(|e| e.set_queue_paused(pause));
                    }
                }
            });
        },
    );
}

fn queue_columns() -> [(&'static str, Width, bool); 6] {
    [
        ("", Width::Fixed(PAD), false),
        ("Account", Width::Share(1.3), false),
        ("Game", Width::Share(0.9), false),
        ("Step", Width::Fixed(150.0), false),
        ("Note", Width::Share(1.8), false),
        ("", Width::Fixed(118.0), false),
    ]
}

pub(super) fn queue_header(ui: &mut Ui) {
    widgets::table_header(ui, &queue_columns());
}

/// The step of a launch in words, and what to add about it.
fn stage_words(stage: &LaunchStage, paused: bool) -> (Status, String) {
    let plain = |icon, words: &str, tone| Status::new(icon, words, tone);
    let held = || plain(Icon::Pause, "Paused", Tone::Muted);
    let none = String::new();
    match stage {
        LaunchStage::Queued if paused => (held(), none),
        LaunchStage::Queued => (plain(Icon::List, "Queued", Tone::Muted), none),
        LaunchStage::Waiting { rate_limited, .. } if paused => {
            let why = if *rate_limited { "Rate limited" } else { "" };
            (held(), why.to_owned())
        }
        LaunchStage::Waiting {
            until,
            rate_limited,
        } => {
            let words = format!("Waiting {}", countdown(seconds_until(*until)));
            let why = if *rate_limited {
                "Rate limited: Roblox asked us to slow down"
            } else {
                ""
            };
            (Status::new(Icon::Clock, words, Tone::Muted), why.to_owned())
        }
        LaunchStage::Authenticating => (plain(Icon::Key, "Signing in", Tone::Plain), none),
        LaunchStage::Starting => (plain(Icon::Refresh, "Starting Roblox", Tone::Plain), none),
        LaunchStage::Started { .. } => (plain(Icon::OkCircle, "Started", Tone::Success), none),
        LaunchStage::Failed { message, next_step } => (
            plain(Icon::Error, "Failed", Tone::Error),
            format!("{message} {next_step}"),
        ),
        LaunchStage::Cancelled => (plain(Icon::Close, "Cancelled", Tone::Muted), none),
    }
}

pub(super) fn queue_rows(app: &mut App, ui: &mut Ui, accounts: &[AccountId]) {
    let widths: Vec<Width> = queue_columns().iter().map(|c| c.1).collect();
    let p = widgets::palette(ui);
    let mut counting = false;
    for &id in accounts {
        let Some(stage) = app.running.stage_of(id).cloned() else {
            continue;
        };
        counting |= matches!(stage, LaunchStage::Waiting { .. });
        let Some(rect) = row(ui, theme::TABLE_ROW) else {
            continue;
        };
        widgets::row_back(ui, rect, false, ui.rect_contains_pointer(rect));
        let cells = widgets::columns(rect, &widths);
        let game = match app.running.targets.get(&id).cloned() {
            Some(target) => app.target_label(&target),
            // Relaunches: where its last client was.
            None => match app.running.seen.get(&id).and_then(|c| c.place) {
                Some(place) => app.game_label(place),
                None => String::new(),
            },
        };
        let (status, why) = stage_words(&stage, app.running.paused);
        let name = app.name_of(id);
        let spoken = [&name, &game, &status.words, &why]
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let spoken = format!("Launch: {spoken}");
        let scope = ui.scope_id().with(("job", id.0));
        ui.interact(rect.with_max_x(cells[5].left()), scope, Sense::hover())
            .widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
        who(app, ui, cells[1], Some(id));
        cell(ui, cells[2], &game, false, p.text2);
        if status.paint(ui, cells[3]) {
            hover_text(ui, cells[3], &status.words);
        }
        cell(ui, cells[4], &why, false, p.text3);
        let end = cells[5].right() - 8.0;
        let area = |width: f32| {
            Rect::from_min_size(
                Pos2::new(end - width, rect.center().y - theme::CONTROL / 2.0),
                vec2(width, theme::CONTROL),
            )
        };
        if !stage.is_final() {
            let label = format!("Cancel the launch of {name}");
            let button = Button::only(Icon::Close, &label);
            if row_button(ui, area(theme::CONTROL), button) {
                app.cancel_launch(id);
            }
        } else if matches!(stage, LaunchStage::Failed { .. })
            && app.health.get(&id) == Some(&SessionHealth::Expired)
        {
            let label = format!("Sign in to {name} again");
            let button = Button::new("Sign in again").name(&label).quiet();
            if row_button(ui, area(104.0), button) {
                app.open_cookie(Some(id));
            }
        }
    }
    if counting {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_keeps_the_window_the_log_and_presence_apart() {
        let mut client = InstanceSnapshot {
            process: ProcessKey { pid: 1, started: 1 },
            account: None,
            connection: ConnectionState::Starting,
            place: None,
            universe: None,
            job: None,
            joined_at: None,
            memory_bytes: 0,
            cpu_percent: 0.0,
            last_error: None,
            responding: Some(true),
            logged: false,
        };
        assert_eq!(client_state(&client).words, "No log yet");
        // Presence says what Roblox says of the account, never of the process.
        let in_game = Some(PresenceKind::InGame);
        assert_eq!(second_line(Some(&client), in_game), "Roblox: in a game");
        assert_eq!(second_line(None, None), "");

        client.logged = true;
        client.connection = ConnectionState::InGame;
        assert_eq!(client_state(&client).words, "In game");
        client.responding = Some(false);
        assert_eq!(client_state(&client).words, "Not responding");
        assert_eq!(
            second_line(Some(&client), Some(PresenceKind::Offline)),
            "Log: In game. Roblox: offline"
        );
    }
}
