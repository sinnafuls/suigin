//! The games page: search, favourites and recent games on the left, the
//! chosen game and its servers on the right.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Key, Rect, Sense, Ui, WidgetInfo, accesskit::Role, pos2, vec2};
use ram_core::account::{JoinTarget, PrivateCode};
use ram_core::roblox::{Game, GameServer, Page as Found, PrivateServer, ServerOrder, User};
use ram_core::settings::{FavouriteGame, RegionSettings};
use ram_core::{AccountId, ApiError, Explain, Explanation, PlaceId, UniverseId};
use ram_engine::EngineError;
use tokio::sync::oneshot;

use crate::app::App;
use crate::background::update;
use crate::dialog::Dialog;
use crate::icons::Icon;
use crate::launch::{game_target, private_server};
use crate::theme::{self, Type};
use crate::view::PageDef;
use crate::view::ScheduleDialog;
use crate::view::regions::Regions;
use crate::widgets::{self, Button, Item, Tone, Width, checkbox, columns, row_back, table_header};

pub(super) const PAGE: PageDef = PageDef {
    title: "Games",
    icon: Icon::Games,
    foot: false,
    count: |_| None,
    actions,
    keys: |_, _| {},
    show,
};

/// How long typing must pause before a search is sent, in seconds.
const PAUSE: f64 = 0.6;
/// What to wait when Roblox limits requests without saying how long.
const DEFAULT_WAIT: Duration = Duration::from_secs(60);
/// A nonsense `Retry-After` must not overflow the clock.
const LONGEST_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
const LIST_ROW: f32 = 48.0;

// ------------------------------------------------------------------- state

/// A failed request, shown where its answer would be.
#[derive(Clone)]
struct Problem {
    why: Explanation,
    /// Roblox asked for quiet until then.
    until: Option<Instant>,
}

impl Problem {
    fn new(error: &EngineError) -> Self {
        let until = match error {
            EngineError::Api(ApiError::RateLimited { retry_after }) => {
                Some(Instant::now() + retry_after.unwrap_or(DEFAULT_WAIT).min(LONGEST_WAIT))
            }
            _ => None,
        };
        Self {
            why: error.explain(),
            until,
        }
    }

    /// Whole seconds still to wait.
    fn wait(&self) -> Option<u64> {
        let left = self.until?.checked_duration_since(Instant::now())?;
        Some(left.as_secs() + u64::from(left.subsec_nanos() > 0))
    }
}

/// A paged list that is filled in the background.
struct Listing<T> {
    items: Vec<T>,
    next: Option<String>,
    /// Which request may still answer. Zero is none.
    serial: u64,
    loading: bool,
    /// An answer arrived.
    loaded: bool,
    problem: Option<Problem>,
}

impl<T> Default for Listing<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next: None,
            serial: 0,
            loading: false,
            loaded: false,
            problem: None,
        }
    }
}

impl<T> Listing<T> {
    fn wanted(&self) -> bool {
        !self.loaded && !self.loading && self.problem.is_none()
    }

    fn finish(&mut self, serial: u64, answer: Result<Found<T>, Problem>, append: bool) {
        if self.serial != serial {
            return;
        }
        self.loading = false;
        match answer {
            Ok(found) => {
                if !append {
                    self.items.clear();
                }
                self.items.extend(found.items);
                self.next = found.next;
                self.loaded = true;
            }
            Err(problem) => self.problem = Some(problem),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ListTab {
    #[default]
    Favourites,
    Recent,
    Results,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GameTab {
    #[default]
    Servers,
    Private,
    Places,
    Find,
}

/// What the right side shows.
struct Chosen {
    /// `None` for a favourite that follows a user.
    place: Option<PlaceId>,
    name: String,
    creator: Option<String>,
    playing: Option<u64>,
    universe: Option<UniverseId>,
    /// The favourite it was picked from.
    favourite: Option<FavouriteGame>,
    /// The request for name and creator that may still answer.
    serial: u64,
}

#[derive(Default)]
enum Finding {
    #[default]
    Idle,
    Looking {
        serial: u64,
        /// Dropping it stops the call.
        _stop: oneshot::Sender<()>,
    },
    Found(User, GameServer),
    Absent(User),
    Failed(Problem),
}

#[derive(Default)]
pub(crate) struct Games {
    pub query: String,
    /// When the query last changed, until it is searched for.
    typed: Option<f64>,
    /// What the results are for.
    searched: String,
    results: Listing<Game>,
    list: ListTab,
    chosen: Option<Chosen>,
    tab: GameTab,
    order: ServerOrder,
    servers: Listing<GameServer>,
    private: Listing<PrivateServer>,
    /// The account the private servers were listed for.
    private_for: Option<AccountId>,
    places: Listing<Game>,
    pub player: String,
    finding: Finding,
    pub regions: Regions,
    /// The server list is ordered by region.
    by_region: bool,
    /// "Join fewest players" is waiting for the server list.
    quietest: Option<u64>,
    /// A private server is being asked for. No second request until it ends.
    creating: bool,
    /// `None` follows the selection on the accounts page.
    joining: Option<Vec<AccountId>>,
    /// Roblox limited requests; nothing is sent before this.
    held: Option<Problem>,
}

impl Games {
    #[cfg(test)]
    pub(crate) fn has_results(&self) -> bool {
        self.results.loaded
    }

    #[cfg(test)]
    pub(crate) fn has_servers(&self) -> bool {
        !self.servers.items.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn join_as(&mut self, ids: Vec<AccountId>) {
        self.joining = Some(ids);
    }

    fn held(&self) -> Option<Problem> {
        self.held.clone().filter(|p| p.wait().is_some())
    }

    fn note(&mut self, problem: &Problem) {
        if problem.until.is_some() {
            self.held = Some(problem.clone());
        }
    }
}

/// The dialogs of this page.
pub(crate) enum GameDialog {
    AddFavourite {
        name: String,
        game: String,
        server: String,
        error: Option<&'static str>,
    },
    Rename {
        favourite: FavouriteGame,
        name: String,
    },
    /// Asked every time: nothing remembers the answer.
    CreateServer {
        account: AccountId,
        /// As shown, so hidden usernames stay hidden.
        who: String,
        universe: UniverseId,
        game: String,
        name: String,
    },
}

// ----------------------------------------------------------------- actions

impl App {
    /// Who a join button starts.
    pub(crate) fn joiners(&self) -> Vec<AccountId> {
        match &self.games.joining {
            Some(ids) => self
                .accounts
                .iter()
                .map(|a| a.id)
                .filter(|id| ids.contains(id))
                .collect(),
            None => self.selected(),
        }
    }

    fn join(&mut self, target: JoinTarget) {
        let ids = self.joiners();
        if ids.is_empty() {
            self.warn(
                "No account is chosen.",
                "Choose who is joining at the top, or select accounts on the Accounts page.",
            );
            return;
        }
        self.save_draft();
        self.launch_jobs_now(ids.into_iter().map(|id| (id, target.clone())).collect());
    }

    /// Loads a page of one of the lists, unless Roblox asked for quiet.
    fn load<T: Send + 'static>(
        &mut self,
        list: fn(&mut Games) -> &mut Listing<T>,
        append: bool,
        work: impl Future<Output = Result<Found<T>, EngineError>> + Send + 'static,
    ) {
        let serial = self.next_serial();
        let held = self.games.held();
        let listing = list(&mut self.games);
        listing.serial = serial;
        listing.problem = held;
        listing.loading = listing.problem.is_none();
        if !listing.loading {
            return;
        }
        self.background.read(async move {
            let answer = work.await.map_err(|error| Problem::new(&error));
            update(move |app| {
                if let Err(problem) = &answer {
                    app.games.note(problem);
                }
                list(&mut app.games).finish(serial, answer, append);
            })
        });
    }

    /// Searches for the typed text, or opens the game it names.
    pub(crate) fn search_games(&mut self) {
        self.games.typed = None;
        let query = self.games.query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        if let Ok(Some(JoinTarget::Place { place })) = game_target(&query, "") {
            self.choose_game(Some(place), String::new(), None);
            return;
        }
        self.games.list = ListTab::Results;
        self.games.results = Listing::default();
        self.games.searched = query;
        self.search_page(None);
    }

    fn search_page(&mut self, cursor: Option<String>) {
        let engine = Arc::clone(&self.engine);
        let query = self.games.searched.clone();
        self.load(|g| &mut g.results, cursor.is_some(), async move {
            Ok(engine.api().search(&query, cursor.as_deref()).await?)
        });
    }

    /// Shows a game. Its name and creator are asked for when not known.
    fn choose_game(
        &mut self,
        place: Option<PlaceId>,
        name: String,
        favourite: Option<FavouriteGame>,
    ) {
        let found = self
            .games
            .results
            .items
            .iter()
            .find(|g| Some(g.place) == place)
            .cloned();
        let known = found.is_some();
        let serial = self.next_serial();
        let games = &mut self.games;
        games.chosen = Some(Chosen {
            place,
            name: found.as_ref().map_or(name, |g| g.name.clone()),
            creator: found.as_ref().and_then(|g| g.creator.clone()),
            playing: found.as_ref().and_then(|g| g.playing),
            universe: found.and_then(|g| g.universe),
            favourite,
            serial,
        });
        games.servers = Listing::default();
        games.private = Listing::default();
        games.places = Listing::default();
        games.finding = Finding::Idle;
        games.quietest = None;
        games.regions.leave();
        games.by_region = false;
        let Some(place) = place.filter(|_| !known && games.held().is_none()) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let answer = engine.api().game(None, place).await;
            update(move |app| {
                let Some(chosen) = app.games.chosen.as_mut().filter(|c| c.serial == serial) else {
                    return;
                };
                match answer {
                    Ok(game) => {
                        // A favourite keeps the name the user gave it.
                        if chosen.favourite.is_none() || chosen.name.is_empty() {
                            chosen.name = game.name;
                        }
                        chosen.creator = game.creator;
                        chosen.playing = game.playing;
                        chosen.universe = game.universe;
                    }
                    Err(error) => {
                        let error = EngineError::Api(error);
                        app.games.note(&Problem::new(&error));
                        app.report(&error);
                    }
                }
            })
        });
    }

    /// Whether Roblox asked for quiet, saying so if it did.
    pub(crate) fn warn_held(&mut self) -> bool {
        let Some(problem) = self.games.held() else {
            return false;
        };
        self.warn(problem.why.message, problem.why.next_step);
        true
    }

    /// Keeps every list quiet after a rate limit met elsewhere on the page.
    pub(crate) fn note_limit(&mut self, error: &EngineError) {
        self.games.note(&Problem::new(error));
    }

    fn load_servers(&mut self, cursor: Option<String>) {
        let Some(place) = self.games.chosen.as_ref().and_then(|c| c.place) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        let order = self.games.order;
        self.load(|g| &mut g.servers, cursor.is_some(), async move {
            engine.servers(None, place, order, cursor.as_deref()).await
        });
    }

    fn load_private(&mut self, viewer: AccountId, cursor: Option<String>) {
        let Some(place) = self.games.chosen.as_ref().and_then(|c| c.place) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.games.private_for = Some(viewer);
        self.load(|g| &mut g.private, cursor.is_some(), async move {
            engine
                .private_servers(viewer, place, cursor.as_deref())
                .await
        });
    }

    /// Reads the private servers again, after one was changed.
    pub(crate) fn reload_private_servers(&mut self) {
        self.games.private = Listing::default();
    }

    /// Sends the one request the user just confirmed.
    fn create_private_server(&mut self) {
        let Some(Dialog::Game(GameDialog::CreateServer {
            account,
            universe,
            name,
            ..
        })) = &self.dialog
        else {
            return;
        };
        let (account, universe, name) = (*account, *universe, name.trim().to_owned());
        if name.is_empty() || self.games.creating || self.warn_held() {
            return;
        }
        self.dialog = None;
        self.games.creating = true;
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let made = engine.create_private_server(account, universe, &name).await;
            update(move |app| {
                app.games.creating = false;
                match made {
                    Ok(()) => {
                        app.info("The private server was created.");
                        app.reload_private_servers();
                    }
                    Err(error) => app.create_failed(&error),
                }
            })
        });
    }

    /// Says whether the server may exist. Nothing is sent again, and no paid
    /// one is offered.
    fn create_failed(&mut self, error: &EngineError) {
        self.note_limit(error);
        match error {
            EngineError::Api(
                ApiError::Network(_) | ApiError::Malformed { .. },
            )
            | EngineError::Api(ApiError::Unexpected {
                status: 500.., ..
            }) => {
                self.reload_private_servers();
                self.warn(
                    "It is not known whether the private server was created.",
                    "Check the list of private servers before you try again.",
                );
            }
            EngineError::Api(ApiError::Unexpected { status, .. }) => self.warn(
                format!("Roblox refused to create a free private server (status {status})."),
                "The game may charge for private servers or not allow them. Suigin only creates free ones.",
            ),
            _ => self.report(error),
        }
    }

    fn load_places(&mut self, cursor: Option<String>) {
        let Some(chosen) = &self.games.chosen else {
            return;
        };
        let (Some(place), universe) = (chosen.place, chosen.universe) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.load(|g| &mut g.places, cursor.is_some(), async move {
            let universe = match universe {
                Some(universe) => universe,
                None => engine.api().universe_of(place).await?,
            };
            Ok(engine.api().places_in(universe, cursor.as_deref()).await?)
        });
    }

    fn join_quietest(&mut self) {
        let Some(place) = self.games.chosen.as_ref().and_then(|c| c.place) else {
            return;
        };
        if let Some(problem) = self.games.held() {
            self.warn(problem.why.message, problem.why.next_step);
            return;
        }
        let serial = self.next_serial();
        self.games.quietest = Some(serial);
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let order = ServerOrder::FewestPlayersFirst;
            let answer = engine.servers(None, place, order, None).await;
            update(move |app| {
                if app.games.quietest != Some(serial) {
                    return;
                }
                app.games.quietest = None;
                match answer {
                    Ok(page) => {
                        let free = page.items.iter().filter(|s| s.playing < s.max_players);
                        match free.min_by_key(|s| s.playing) {
                            Some(server) => app.join(JoinTarget::Server {
                                place,
                                job: server.job,
                            }),
                            None => app.warn(
                                "No server with a free place was found.",
                                "Join any server, or try again shortly.",
                            ),
                        }
                    }
                    Err(error) => {
                        app.games.note(&Problem::new(&error));
                        app.report(&error);
                    }
                }
            })
        });
    }

    pub(crate) fn find_in_game(&mut self) {
        let Some(place) = self.games.chosen.as_ref().and_then(|c| c.place) else {
            return;
        };
        let name = self.games.player.trim().to_owned();
        if name.is_empty() {
            return;
        }
        if let Some(problem) = self.games.held() {
            self.games.finding = Finding::Failed(problem);
            return;
        }
        let serial = self.next_serial();
        let (stop, stopped) = oneshot::channel::<()>();
        self.games.finding = Finding::Looking {
            serial,
            _stop: stop,
        };
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let search = async {
                let user = engine.api().find_user(&name).await?;
                let server = engine.find_player(None, place, user.id).await?;
                Ok::<_, EngineError>((user, server))
            };
            let answer = tokio::select! {
                biased;
                _ = stopped => None,
                answer = search => Some(answer),
            };
            update(move |app| {
                let current = matches!(
                    app.games.finding,
                    Finding::Looking { serial: s, .. } if s == serial
                );
                let Some(answer) = answer.filter(|_| current) else {
                    return;
                };
                app.games.finding = match answer {
                    Ok((user, Some(server))) => Finding::Found(user, server),
                    Ok((user, None)) => Finding::Absent(user),
                    Err(error) => {
                        let mut problem = Problem::new(&error);
                        app.games.note(&problem);
                        if matches!(error, EngineError::Api(ApiError::NotFound)) {
                            problem.why = Explanation {
                                message: "There is no Roblox user with that name.".to_owned(),
                                next_step: "Check the spelling of the username.".to_owned(),
                            };
                        }
                        Finding::Failed(problem)
                    }
                };
            })
        });
    }

    /// Edits the favourites in the write queue, starting from what is saved
    /// then, so that two quick edits cannot undo each other.
    pub(crate) fn edit_favourites(
        &mut self,
        edit: impl FnOnce(&mut Vec<FavouriteGame>) + Send + 'static,
    ) {
        let engine = Arc::clone(&self.engine);
        self.change(async move {
            let mut games = engine.favourites()?;
            edit(&mut games);
            engine.set_favourites(games).await
        });
    }

    pub(crate) fn add_favourite(&mut self, name: String, target: JoinTarget) {
        self.edit_favourites(move |games| {
            if !games.iter().any(|g| g.target == target) {
                games.push(FavouriteGame { name, target });
            }
        });
    }

    fn remove_favourite(&mut self, gone: FavouriteGame) {
        if let Some(chosen) = &mut self.games.chosen
            && chosen.favourite.as_ref() == Some(&gone)
        {
            chosen.favourite = None;
            if chosen.place.is_none() {
                self.games.chosen = None;
            }
        }
        self.edit_favourites(move |games| {
            if let Some(at) = games.iter().position(|g| *g == gone) {
                games.remove(at);
            }
        });
    }

    fn submit_favourite(&mut self) {
        let Some(Dialog::Game(dialog)) = &mut self.dialog else {
            return;
        };
        match dialog {
            GameDialog::AddFavourite {
                name,
                game,
                server,
                error,
            } => {
                let target = match game_target(game, server) {
                    Ok(Some(target)) => target,
                    Ok(None) => {
                        *error = Some("Enter a game link or place ID.");
                        return;
                    }
                    Err(why) => {
                        *error = Some(why);
                        return;
                    }
                };
                let typed = name.trim().to_owned();
                let name = match &target {
                    _ if !typed.is_empty() => typed,
                    JoinTarget::Place { place }
                    | JoinTarget::Server { place, .. }
                    | JoinTarget::PrivateServer { place, .. } => format!("Place {place}"),
                    JoinTarget::FollowUser { .. } => "Followed user".to_owned(),
                };
                self.dialog = None;
                self.games.list = ListTab::Favourites;
                self.add_favourite(name, target);
            }
            GameDialog::Rename { favourite, name } => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return;
                }
                let old = favourite.clone();
                self.dialog = None;
                if let Some(chosen) = &mut self.games.chosen
                    && chosen.favourite.as_ref() == Some(&old)
                {
                    chosen.name.clone_from(&name);
                    chosen.favourite = Some(FavouriteGame {
                        name: name.clone(),
                        target: old.target.clone(),
                    });
                }
                self.edit_favourites(move |games| {
                    if let Some(game) = games.iter_mut().find(|g| **g == old) {
                        game.name = name;
                    }
                });
            }
            GameDialog::CreateServer { .. } => self.create_private_server(),
        }
    }

    /// The name of another user, which may be one of the accounts.
    pub(crate) fn user_label(&self, user: &User) -> String {
        if self.settings.general.hide_usernames
            && let Some(own) = self.accounts.iter().find(|a| a.user_id == user.id)
        {
            return self.name_of(own.id);
        }
        if user.name.is_empty() {
            format!("User {}", user.id)
        } else if user.display_name.is_empty() || user.display_name == user.name {
            user.name.clone()
        } else {
            format!("{} (@{})", user.display_name, user.name)
        }
    }

    /// Opens a game for the demo and the tests.
    pub(crate) fn show_game(&mut self, place: PlaceId, tab: GameTab) {
        let favourite = self
            .favourites
            .iter()
            .find(|f| matches!(f.target, JoinTarget::Place { place: p } if p == place))
            .cloned();
        let name = favourite.as_ref().map(|f| f.name.clone());
        self.choose_game(Some(place), name.unwrap_or_default(), favourite);
        self.games.tab = tab;
    }
}

// ----------------------------------------------------------------- drawing

/// A game's icon, or its initial while there is none.
fn game_picture(app: &App, ui: &Ui, rect: Rect, place: Option<PlaceId>, name: &str) {
    let icon = place.and_then(|place| app.game_icon(place));
    let icon = icon.map(|icon| widgets::Face {
        grey: icon.clone(),
        colour: icon,
    });
    widgets::face(ui, rect, icon.as_ref(), name, false, theme::RADIUS_CONTROL);
}

/// `18214` as `18.2K`.
fn short(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{:.1}K", count as f64 / 1e3),
        _ => format!("{:.1}M", count as f64 / 1e6),
    }
}

fn actions(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    ui.label(Type::Body.text("Joining as").color(p.text3));
    let ids = app.joiners();
    let summary = match ids.as_slice() {
        [] => "No account".to_owned(),
        [one] => app.name_of(*one),
        many => format!("{} accounts", many.len()),
    };
    let button = ui.add(
        Button::new(&summary)
            .trailing(Icon::Down)
            .name("Joining as"),
    );
    egui::Popup::menu(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(240.0);
            let mut follow = app.games.joining.is_none();
            if checkbox(ui, &mut follow, "Follow the Accounts selection").changed() {
                app.games.joining = (!follow).then(|| app.selected());
            }
            ui.separator();
            let rows = app.accounts.len();
            egui::ScrollArea::vertical().max_height(280.0).show_rows(
                ui,
                20.0,
                rows,
                |ui, range| {
                    for at in range {
                        let id = app.accounts[at].id;
                        let mut on = ids.contains(&id);
                        let name = app.name_of(id);
                        if checkbox(ui, &mut on, &name).changed() {
                            let mut list = ids.clone();
                            if on {
                                list.push(id);
                            } else {
                                list.retain(|other| *other != id);
                            }
                            app.games.joining = Some(list);
                        }
                    }
                },
            );
        });
}

fn show(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    let width = if app.narrow { 208.0 } else { 260.0 };
    egui::Panel::left("find a game")
        .resizable(false)
        .exact_size(width)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.background).inner_margin(8))
        .show(ui, |ui| {
            let edge = ui.clip_rect();
            ui.painter()
                .vline(edge.right() - 0.5, edge.y_range(), (1.0, p.border));
            finder(app, ui);
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| game(app, ui));
}

struct Entry {
    title: String,
    about: String,
    end: String,
    place: Option<PlaceId>,
    favourite: Option<FavouriteGame>,
}

fn entry_of(app: &App, at: usize) -> Entry {
    match app.games.list {
        ListTab::Favourites => {
            let favourite = app.favourites[at].clone();
            let (place, about) = match &favourite.target {
                JoinTarget::Place { place } => (Some(*place), format!("Place {place}")),
                JoinTarget::Server { place, .. } => (Some(*place), "A server".to_owned()),
                JoinTarget::PrivateServer { place, .. } => {
                    (Some(*place), "Private server".to_owned())
                }
                JoinTarget::FollowUser { .. } => (None, "Follows a user".to_owned()),
            };
            Entry {
                title: favourite.name.clone(),
                about,
                end: String::new(),
                place,
                favourite: Some(favourite),
            }
        }
        ListTab::Recent => {
            let game = &app.recent[at];
            Entry {
                title: if game.name.is_empty() {
                    format!("Place {}", game.place)
                } else {
                    game.name.clone()
                },
                about: format!("Place {}", game.place),
                end: String::new(),
                place: Some(game.place),
                favourite: None,
            }
        }
        ListTab::Results => {
            let game = &app.games.results.items[at];
            Entry {
                title: game.name.clone(),
                about: game.creator.clone().unwrap_or_default(),
                end: game.playing.map(short).unwrap_or_default(),
                place: Some(game.place),
                favourite: None,
            }
        }
    }
}

fn list_row(app: &App, ui: &mut Ui, entry: &Entry) -> bool {
    let p = widgets::palette(ui);
    let size = vec2(ui.available_width(), LIST_ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let on = app.games.chosen.as_ref().is_some_and(|c| {
        c.place == entry.place && (entry.favourite.is_none() || c.favourite == entry.favourite)
    });
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &entry.title));
    if on || response.hovered() {
        let fill = if on { p.selected } else { p.hover };
        ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
    }
    widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
    let picture =
        Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), vec2(32.0, 32.0));
    game_picture(app, ui, picture, entry.place, &entry.title);
    let end = ui
        .painter()
        .layout_no_wrap(entry.end.clone(), Type::Secondary.font(), p.text3);
    let left = picture.right() + 10.0;
    let room = rect.right() - 16.0 - end.size().x - left;
    let at = pos2(
        rect.right() - 8.0 - end.size().x,
        rect.center().y - end.size().y / 2.0,
    );
    ui.painter().galley(at, end, p.text3);
    let lines = [
        (&entry.title, Type::Strong, p.text, rect.center().y - 9.0),
        (
            &entry.about,
            Type::Secondary,
            p.text3,
            rect.center().y + 9.0,
        ),
    ];
    for (text, style, colour, y) in lines {
        widgets::line(
            ui.painter(),
            pos2(left, y),
            Align2::LEFT_CENTER,
            room,
            text,
            style,
            colour,
        );
    }
    response.clicked()
}

fn finder(app: &mut App, ui: &mut Ui) {
    let now = ui.input(|i| i.time);
    let p = widgets::palette(ui);
    let label = ui.label(Type::Secondary.text("Search games").color(p.text2));
    let search = widgets::field(
        ui,
        egui::TextEdit::singleline(&mut app.games.query)
            .hint_text("Name, link or place ID")
            .desired_width(f32::INFINITY),
    )
    .labelled_by(label.id);
    if search.changed() {
        app.games.typed = Some(now);
        // An answer for the old text is not wanted any more.
        app.games.results.serial = 0;
        app.games.results.loading = false;
    }
    let entered = search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let paused = app.games.typed.map(|at| now - at);
    if entered || (paused.is_some_and(|t| t >= PAUSE) && app.games.held().is_none()) {
        app.search_games();
    } else if let Some(waited) = paused {
        let left = (PAUSE - waited).max(0.5);
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(left));
    }
    widgets::tabs(
        ui,
        &mut app.games.list,
        &[
            (ListTab::Favourites, "Favourites"),
            (ListTab::Recent, "Recent"),
            (ListTab::Results, "Results"),
        ],
    );
    let list = app.games.list;
    let count = match list {
        ListTab::Favourites => app.favourites.len(),
        ListTab::Recent => app.recent.len(),
        ListTab::Results => app.games.results.items.len(),
    };
    let foot = egui::Panel::bottom("list foot")
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new());
    foot.show(ui, |ui| match list {
        ListTab::Favourites => {
            let add = Button::new("Add favourite\u{2026}")
                .icon(Icon::Plus)
                .width(ui.available_width());
            if ui.add(add).clicked() {
                app.dialog = Some(Dialog::Game(GameDialog::AddFavourite {
                    name: String::new(),
                    game: String::new(),
                    server: String::new(),
                    error: None,
                }));
            }
        }
        ListTab::Recent => {}
        ListTab::Results => {
            if list_state(ui, &app.games.results) {
                match app.games.results.next.clone() {
                    Some(next) => app.search_page(Some(next)),
                    None => app.search_page(None),
                }
            }
        }
    });
    if count == 0 {
        let words = match list {
            ListTab::Favourites => "No favourites yet. Add one below, or with the star of a game.",
            ListTab::Recent => "No games played from this app yet.",
            ListTab::Results if app.games.results.loaded => "No game matches that search.",
            ListTab::Results => "Search for a game by name, or paste its link or place ID.",
        };
        widgets::hint(ui, words);
        return;
    }
    let mut picked = None;
    ui.spacing_mut().item_spacing.y = 2.0;
    egui::ScrollArea::vertical()
        .id_salt(list as u8)
        .auto_shrink(false)
        .show_rows(ui, LIST_ROW, count, |ui, range| {
            for at in range {
                let entry = entry_of(app, at);
                if list_row(app, ui, &entry) {
                    picked = Some(entry);
                }
            }
        });
    if let Some(entry) = picked {
        app.choose_game(entry.place, entry.title, entry.favourite);
    }
}

/// The spinner, the failure or "Load more" under a list. True asks for a
/// retry or for the next page.
fn list_state<T>(ui: &mut Ui, list: &Listing<T>) -> bool {
    if list.loading {
        widgets::working(ui, "Loading\u{2026}");
        false
    } else if let Some(problem) = &list.problem {
        failure(ui, problem)
    } else {
        list.next.is_some() && ui.add(Button::new("Load more")).clicked()
    }
}

/// A failure with the wait Roblox asked for. True asks for a retry.
fn failure(ui: &mut Ui, problem: &Problem) -> bool {
    widgets::remark(ui, Icon::Error, Tone::Error, &problem.why.message);
    let wait = problem.wait();
    match wait {
        Some(seconds) => {
            widgets::hint(ui, &format!("Try again in {seconds} seconds."));
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        None => {
            widgets::hint(ui, &problem.why.next_step);
        }
    }
    ui.add(Button::new("Try again").enabled(wait.is_none()))
        .clicked()
}

fn padded(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn game(app: &mut App, ui: &mut Ui) {
    let Some(chosen) = &app.games.chosen else {
        padded(ui, |ui| {
            ui.label(Type::Dialog.text("Choose a game"));
            widgets::text(
                ui,
                "Pick a favourite or a recent game, search by name, or paste a game link or \
                 place ID into the search field.",
            );
        });
        return;
    };
    let place = chosen.place;
    ui.spacing_mut().item_spacing.y = 0.0;
    padded(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        header(app, ui);
        if place.is_some() {
            widgets::tabs(
                ui,
                &mut app.games.tab,
                &[
                    (GameTab::Servers, "Servers"),
                    (GameTab::Private, "Private servers"),
                    (GameTab::Places, "Places"),
                    (GameTab::Find, "Find a player"),
                ],
            );
        }
    });
    let Some(place) = place else {
        return;
    };
    match app.games.tab {
        GameTab::Servers => servers(app, ui, place),
        GameTab::Private => private(app, ui, place),
        GameTab::Places => places(app, ui),
        GameTab::Find => find(app, ui, place),
    }
}

fn header(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    let Some(chosen) = &app.games.chosen else {
        return;
    };
    let place = chosen.place;
    let name = match (chosen.name.is_empty(), place) {
        (true, Some(place)) => format!("Place {place}"),
        _ => chosen.name.clone(),
    };
    let mut about = Vec::new();
    if let Some(creator) = &chosen.creator {
        about.push(format!("By {creator}"));
    }
    if let Some(playing) = chosen.playing {
        about.push(format!("{} playing", short(playing)));
    }
    let favourite = chosen.favourite.clone().or_else(|| {
        app.favourites
            .iter()
            .find(|f| matches!(f.target, JoinTarget::Place { place: p } if Some(p) == place))
            .cloned()
    });
    // A favourite that is not just the game has its own way in.
    let special = chosen
        .favourite
        .as_ref()
        .map(|f| f.target.clone())
        .filter(|t| !matches!(t, JoinTarget::Place { .. }));
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        game_picture(app, ui, rect, place, &name);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(egui::Label::new(Type::Dialog.text(&name)).truncate());
            let text = Type::Body.text(about.join(", ")).color(p.text3);
            ui.add(egui::Label::new(text).truncate());
        });
    });
    ui.horizontal_wrapped(|ui| {
        let words = match &special {
            Some(JoinTarget::PrivateServer { .. }) => "Join private server",
            Some(JoinTarget::Server { .. }) => "Join that server",
            Some(JoinTarget::FollowUser { .. }) => "Follow",
            _ => "Join any server",
        };
        let join = Button::new(words).primary().icon(Icon::Play);
        if ui.add(join).clicked()
            && let Some(target) = special
                .clone()
                .or_else(|| place.map(|place| JoinTarget::Place { place }))
        {
            app.join(target);
        }
        if let Some(place) = place {
            let quiet = Button::new("Join fewest players").busy(app.games.quietest.is_some());
            if ui.add(quiet).clicked() {
                app.join_quietest();
            }
            match &favourite {
                Some(favourite) => {
                    let remove = Button::new("Remove from favourites").icon(Icon::Star);
                    if ui.add(remove).clicked() {
                        app.remove_favourite(favourite.clone());
                    }
                }
                None => {
                    let add = Button::new("Add to favourites").icon(Icon::Star);
                    if ui.add(add).clicked() {
                        app.add_favourite(name.clone(), JoinTarget::Place { place });
                    }
                }
            }
        } else if let Some(favourite) = &favourite
            && ui.add(Button::new("Remove from favourites")).clicked()
        {
            app.remove_favourite(favourite.clone());
        }
        if let Some(favourite) = favourite
            && ui.add(Button::new("Rename")).clicked()
        {
            app.dialog = Some(Dialog::Game(GameDialog::Rename {
                name: favourite.name.clone(),
                favourite,
            }));
        }
    });
}

/// One row of a table. Put its cells with [`text_cell`] and [`button_cell`].
fn row(ui: &mut Ui, widths: &[Width], at: usize, cells: impl FnOnce(&mut Ui, &[Rect])) {
    let size = vec2(ui.available_width(), theme::TABLE_ROW);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    row_back(ui, rect, false, ui.rect_contains_pointer(rect));
    let parts = columns(rect, widths);
    ui.push_id(at, |ui| cells(ui, &parts));
}

fn text_cell(ui: &Ui, cell: Rect, pad: f32, text: &str) {
    widgets::line(
        ui.painter(),
        pos2(cell.left() + pad, cell.center().y),
        Align2::LEFT_CENTER,
        cell.width() - pad - 8.0,
        text,
        Type::Body,
        widgets::palette(ui).text2,
    );
}

fn button_cell(ui: &mut Ui, cell: Rect, buttons: impl FnOnce(&mut Ui)) {
    let builder = egui::UiBuilder::new()
        .max_rect(cell.shrink2(vec2(4.0, 2.0)))
        .layout(egui::Layout::left_to_right(egui::Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        buttons(ui);
    });
}

/// A table with its header, virtualised rows and the state of its list under
/// them. True asks for a retry or the next page.
fn table<T>(
    ui: &mut Ui,
    salt: &str,
    header: &[(&str, Width, bool)],
    list: &Listing<T>,
    empty: &str,
    mut cells: impl FnMut(&mut Ui, &[Rect], &T),
) -> bool {
    let mut more = false;
    egui::Panel::bottom("table foot")
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            if list.loading || list.problem.is_some() || list.next.is_some() {
                padded(ui, |ui| more = list_state(ui, list));
            }
        });
    ui.spacing_mut().item_spacing.y = 0.0;
    table_header(ui, header);
    if list.items.is_empty() {
        if list.loaded {
            padded(ui, |ui| {
                widgets::text(ui, empty);
            });
        }
        return more;
    }
    let widths: Vec<Width> = header.iter().map(|c| c.1).collect();
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink(false)
        .show_rows(ui, theme::TABLE_ROW, list.items.len(), |ui, range| {
            for at in range {
                row(ui, &widths, at, |ui, parts| {
                    cells(ui, parts, &list.items[at]);
                });
            }
        });
    more
}

/// [`SERVER_COLUMNS`] with where the server is.
const REGION_COLUMNS: [(&str, Width, bool); 5] = [
    ("    Players", Width::Share(1.0), false),
    ("Ping", Width::Fixed(64.0), false),
    ("Region", Width::Share(1.2), false),
    ("Server ID", Width::Share(0.6), false),
    ("", Width::Fixed(116.0), false),
];

const SERVER_COLUMNS: [(&str, Width, bool); 4] = [
    ("    Players", Width::Share(1.0), false),
    ("Ping", Width::Fixed(72.0), false),
    ("Server ID", Width::Share(1.0), false),
    ("", Width::Fixed(116.0), false),
];

/// The cells of a server row, with a region column when there are five.
/// Returns true when Join was pressed.
fn server_cells(app: &mut App, ui: &mut Ui, parts: &[Rect], server: &GameServer) -> bool {
    let p = widgets::palette(ui);
    let players = format!("{} / {}", server.playing, server.max_players);
    text_cell(ui, parts[0], 16.0, &players);
    let full = server.playing >= server.max_players;
    let bar = Rect::from_min_size(
        pos2(parts[0].left() + 72.0, parts[0].center().y - 2.0),
        vec2((parts[0].width() - 88.0).clamp(0.0, 80.0), 4.0),
    );
    let part = server.playing as f32 / server.max_players.max(1) as f32;
    ui.painter().rect_filled(bar, 2, p.raised);
    let filled = bar.with_max_x(bar.left() + bar.width() * part.min(1.0));
    ui.painter().rect_filled(filled, 2, p.text3);
    let ping = server.ping_ms.map(|ms| format!("{ms} ms"));
    text_cell(ui, parts[1], 0.0, ping.as_deref().unwrap_or("\u{2013}"));
    let id = server.job.to_string();
    let short_id: String = id.chars().take(8).collect();
    let end = parts.len() - 1;
    if parts.len() == REGION_COLUMNS.len() {
        let format = &app.settings.regions.format;
        let region = app.games.regions.words(server.job, format);
        text_cell(ui, parts[2], 0.0, region.as_deref().unwrap_or("\u{2013}"));
    }
    text_cell(ui, parts[end - 1], 0.0, &short_id);
    let mut join = false;
    button_cell(ui, parts[end], |ui| {
        let name = format!("Copy server ID {short_id}");
        if ui.add(Button::only(Icon::Copy, &name)).clicked() {
            ui.ctx().copy_text(id.clone());
            app.info("Copied the server ID.");
        }
        let words = if full { "Full" } else { "Join" };
        let name = format!("{words} server {short_id}");
        let button = Button::new(words).name(&name).enabled(!full);
        join = ui.add(button).clicked();
    });
    join
}

fn region_button(app: &mut App, ui: &mut Ui, place: PlaceId) {
    if app.games.regions.running() {
        if ui
            .add(Button::new("Stop").name("Stop asking for regions"))
            .clicked()
        {
            app.games.regions.stop();
        }
        return;
    }
    let ready = !app.games.servers.items.is_empty()
        && RegionSettings::usable_address(&app.settings.regions.lookup_address);
    if ui.add(Button::new("Show regions").enabled(ready)).clicked() {
        let jobs = app.games.servers.items.iter().map(|s| s.job).collect();
        app.show_regions(place, jobs);
    }
}

fn region_notes(app: &App, ui: &mut Ui) {
    if !RegionSettings::usable_address(&app.settings.regions.lookup_address) {
        widgets::hint(
            ui,
            "To show regions, enter a lookup address in Settings, General.",
        );
    }
    if let Some(why) = &app.games.regions.stopped {
        widgets::hint(ui, &format!("{} {}", why.message, why.next_step));
    }
}

fn servers(app: &mut App, ui: &mut Ui, place: PlaceId) {
    if app.games.servers.wanted() {
        app.load_servers(None);
    }
    padded(ui, |ui| {
        ui.horizontal(|ui| {
            let orders = [
                (ServerOrder::FewestPlayersFirst, "Fewest players"),
                (ServerOrder::MostPlayersFirst, "Most players"),
            ];
            let current = orders.iter().find(|o| o.0 == app.games.order);
            let current = if app.games.by_region {
                "Region"
            } else {
                current.map_or("", |o| o.1)
            };
            let regions = app.settings.regions.on();
            let mut order = app.games.order;
            let mut by_region = app.games.by_region && regions;
            widgets::select(ui, "Sort by", current, None, |ui| {
                for (each, name) in orders {
                    if widgets::menu_item(ui, Item::new(name)).clicked() {
                        order = each;
                        by_region = false;
                    }
                }
                if regions && widgets::menu_item(ui, Item::new("Region")).clicked() {
                    by_region = true;
                }
            });
            let refresh =
                Button::only(Icon::Refresh, "Refresh servers").busy(app.games.servers.loading);
            // The list is read again to undo the order by region.
            let back = app.games.by_region && !by_region;
            app.games.by_region = by_region;
            if ui.add(refresh).clicked() || order != app.games.order || back {
                app.games.order = order;
                app.games.servers = Listing::default();
                app.games.regions.leave();
            }
            if regions {
                region_button(app, ui, place);
            }
        });
        if app.settings.regions.on() {
            region_notes(app, ui);
        }
    });
    // Taken out so that a row can act on the app.
    let mut list = std::mem::take(&mut app.games.servers);
    let columns: &[_] = if app.settings.regions.on() {
        &REGION_COLUMNS
    } else {
        &SERVER_COLUMNS
    };
    if app.games.by_region {
        let format = &app.settings.regions.format;
        app.games.regions.sort(&mut list.items, format);
    }
    let mut join = None;
    let empty = "No public servers are running.";
    let more = table(ui, "servers", columns, &list, empty, |ui, parts, server| {
        if server_cells(app, ui, parts, server) {
            join = Some(server.job);
        }
    });
    let next = list.next.clone();
    app.games.servers = list;
    if let Some(job) = join {
        app.join(JoinTarget::Server { place, job });
    }
    if more {
        app.load_servers(next);
    }
}

fn private(app: &mut App, ui: &mut Ui, place: PlaceId) {
    let Some(&viewer) = app.joiners().first() else {
        padded(ui, |ui| {
            widgets::text(
                ui,
                "Private servers are listed for an account. Choose who is joining at the top.",
            );
        });
        return;
    };
    if app.games.private_for != Some(viewer) {
        app.games.private = Listing::default();
    }
    if app.games.private.wanted() {
        app.load_private(viewer, None);
    }
    let name = app.name_of(viewer);
    let known = app.games.chosen.as_ref().and_then(|c| {
        let universe = c.universe?;
        Some((universe, c.name.clone()))
    });
    let mut create = false;
    padded(ui, |ui| {
        widgets::hint(ui, &format!("Private servers that {name} can join."));
        if known.is_some() {
            let button = Button::new("Create free server").enabled(!app.games.creating);
            create = ui.add(button.busy(app.games.creating)).clicked();
        }
    });
    if create && let Some((universe, game)) = known {
        app.dialog = Some(Dialog::Game(GameDialog::CreateServer {
            account: viewer,
            who: name.clone(),
            universe,
            game,
            name: "My server".to_owned(),
        }));
    }
    let list = std::mem::take(&mut app.games.private);
    let header = [
        ("    Name", Width::Share(1.4), false),
        ("Owner", Width::Share(1.0), false),
        ("Players", Width::Fixed(72.0), false),
        ("", Width::Fixed(184.0), false),
    ];
    let mut join = None;
    let mut renew = None;
    let own = app.account(viewer).map(|a| a.user_id);
    let empty = "This account has no private server of this game.";
    let more = table(ui, "private", &header, &list, empty, |ui, parts, server| {
        text_cell(ui, parts[0], 16.0, &server.name);
        let owner = server.owner.as_ref().map(|o| app.user_label(o));
        text_cell(ui, parts[1], 0.0, owner.as_deref().unwrap_or("\u{2013}"));
        let players = format!("{} / {}", server.playing, server.max_players);
        text_cell(ui, parts[2], 0.0, &players);
        button_cell(ui, parts[3], |ui| {
            let name = format!("Join private server {}", server.name);
            if ui.add(Button::new("Join").name(&name)).clicked() {
                join = Some(server.access_code.clone());
            }
            // Only the owner can change a private server.
            if let Some(id) = server.id
                && server.owner.as_ref().map(|o| o.id) == own
            {
                let name = format!("Renew the join code of {}", server.name);
                if ui.add(Button::new("New code").name(&name)).clicked() {
                    renew = Some((id, server.name.clone()));
                }
            }
        });
    });
    let next = list.next.clone();
    app.games.private = list;
    if let Some(code) = join {
        app.join(JoinTarget::PrivateServer {
            place,
            link_code: PrivateCode(String::new()),
            access_code: Some(code),
        });
    }
    if let Some((server, name)) = renew {
        app.dialog = Some(Dialog::Schedule(ScheduleDialog::RenewCode {
            account: viewer,
            server,
            name,
        }));
    }
    if more {
        app.load_private(viewer, next);
    }
}

fn places(app: &mut App, ui: &mut Ui) {
    if app.games.places.wanted() {
        app.load_places(None);
    }
    let list = std::mem::take(&mut app.games.places);
    let header = [
        ("    Name", Width::Share(1.4), false),
        ("Place ID", Width::Share(1.0), false),
        ("", Width::Fixed(132.0), false),
    ];
    let mut join = None;
    let mut open = None;
    let empty = "This game has no places to show.";
    let more = table(ui, "places", &header, &list, empty, |ui, parts, place| {
        text_cell(ui, parts[0], 16.0, &place.name);
        text_cell(ui, parts[1], 0.0, &place.place.to_string());
        button_cell(ui, parts[2], |ui| {
            let name = format!("Show servers of {}", place.name);
            if ui.add(Button::new("Servers").name(&name)).clicked() {
                open = Some((place.place, place.name.clone()));
            }
            let name = format!("Join place {}", place.name);
            if ui.add(Button::new("Join").name(&name)).clicked() {
                join = Some(place.place);
            }
        });
    });
    let next = list.next.clone();
    app.games.places = list;
    if let Some(place) = join {
        app.join(JoinTarget::Place { place });
    }
    if let Some((place, name)) = open {
        app.choose_game(Some(place), name, None);
        app.games.tab = GameTab::Servers;
    } else if more {
        app.load_places(next);
    }
}

fn find(app: &mut App, ui: &mut Ui, place: PlaceId) {
    let looking = matches!(app.games.finding, Finding::Looking { .. });
    let mut start = false;
    let mut stop = false;
    padded(ui, |ui| {
        ui.horizontal(|ui| {
            let field = widgets::field(
                ui,
                egui::TextEdit::singleline(&mut app.games.player)
                    .hint_text("Username")
                    .desired_width(200.0),
            );
            field.widget_info(|| {
                WidgetInfo::labeled(Role::TextInput, true, "Username of the player")
            });
            start = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let button = Button::new("Find").icon(Icon::Search).busy(looking);
            start |= ui.add(button).clicked();
        });
        if looking {
            ui.horizontal(|ui| {
                widgets::working(ui, "Looking through the servers. This can take a while.");
                stop = ui.add(Button::new("Cancel")).clicked();
            });
        }
    });
    if stop {
        app.games.finding = Finding::Idle;
    } else if start && !looking {
        app.find_in_game();
    }
    let finding = std::mem::take(&mut app.games.finding);
    let mut retry = false;
    let mut join = None;
    match &finding {
        Finding::Idle => padded(ui, |ui| {
            widgets::hint(
                ui,
                "Finds the public server of this game that a player is in.",
            );
        }),
        Finding::Looking { .. } => {}
        Finding::Found(user, server) => {
            let name = app.user_label(user);
            padded(ui, |ui| {
                widgets::text(ui, &format!("{name} is in this server."));
            });
            table_header(ui, &SERVER_COLUMNS);
            let widths: Vec<Width> = SERVER_COLUMNS.iter().map(|c| c.1).collect();
            row(ui, &widths, 0, |ui, parts| {
                if server_cells(app, ui, parts, server) {
                    join = Some(server.job);
                }
            });
        }
        Finding::Absent(user) => {
            let name = app.user_label(user);
            padded(ui, |ui| {
                widgets::text(ui, &format!("{name} was not found in a public server."));
                widgets::hint(
                    ui,
                    "They may be in another game, in a private server, or past the servers \
                     that were read.",
                );
            });
        }
        Finding::Failed(problem) => padded(ui, |ui| retry = failure(ui, problem)),
    }
    app.games.finding = finding;
    if let Some(job) = join {
        app.join(JoinTarget::Server { place, job });
    }
    if retry {
        app.find_in_game();
    }
}

/// The content of a dialog of this page. Returns what to do next.
pub(super) fn dialog(ui: &mut Ui, dialog: &mut GameDialog) -> Option<fn(&mut App)> {
    let creating = matches!(dialog, GameDialog::CreateServer { .. });
    let mut submit = false;
    let mut entry = |ui: &mut Ui, label: &str, text: &mut String, hint: &str| {
        // A private server link or code lets anyone in, so it is not shown.
        let secret = label == "Server" && private_server(text);
        let edit = egui::TextEdit::singleline(text)
            .password(secret)
            .hint_text(hint)
            .desired_width(f32::INFINITY);
        let field = widgets::labelled(ui, label, edit);
        submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    };
    let yes = match dialog {
        GameDialog::AddFavourite {
            name,
            game,
            server,
            error,
        } => {
            widgets::dialog_title(ui, "Add a favourite");
            entry(ui, "Name", name, "Optional");
            entry(ui, "Game", game, "Game link or place ID");
            entry(ui, "Server", server, "Server ID, private link, or empty");
            if let Some(why) = error {
                widgets::remark(ui, Icon::Error, Tone::Error, why);
            }
            "Add"
        }
        GameDialog::Rename { name, .. } => {
            widgets::dialog_title(ui, "Rename favourite");
            entry(ui, "New name", name, "");
            "Rename"
        }
        GameDialog::CreateServer {
            who, game, name, ..
        } => {
            widgets::dialog_title(ui, "Create a private server?");
            widgets::text(ui, &format!("Account: {who}"));
            widgets::text(ui, &format!("Game: {game}"));
            widgets::text(ui, "Price: Free (0 Robux)");
            widgets::hint(
                ui,
                "If the game charges for private servers, Roblox refuses. Nothing is paid.",
            );
            entry(ui, "Server name", name, "");
            "Create"
        }
    };
    let answers = widgets::footer(
        ui,
        &[],
        &[Button::new("Cancel"), Button::new(yes).primary()],
    );
    if answers[0].clicked() {
        Some(|app| app.dialog = None)
    // Only the button creates: Enter in the name box does not.
    } else if answers[1].clicked() || submit && !creating {
        Some(App::submit_favourite)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_counts_are_shortened() {
        assert_eq!(short(999), "999");
        assert_eq!(short(18_214), "18.2K");
        assert_eq!(short(2_140_000), "2.1M");
    }
}
