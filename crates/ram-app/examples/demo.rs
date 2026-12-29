//! The window on in-memory fakes. Nothing here reaches Roblox or the disk
//! unless a flag asks for output.
//!
//! ```text
//! cargo run --release -p ram-app --example demo -- [accounts]
//!     --measure          print start-up and scrolling frame times, then close
//!     --shots <folder>   save a picture of every screen, then close
//!     --first-run        start without an account file
//!     --locked           protect the file with the password `demo`
//!     --damaged          start with an account file that cannot be read
//!     --no-checks        leave the sign-in column unknown, for measuring
//!     --light            start with the white theme
//!     --clients          fake running clients and sessions; --shots takes those pages
//!     --size <w>x<h>     the window size for --shots
//!     --zoom <factor>    scale the interface for --shots
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use ram_app::{FrameReport, FrameRequest, Probe, Scene};
use ram_core::account::{JobId, JoinTarget, PrivateCode};
use ram_core::groups::{GroupConfig, GroupRotation, JoinMode, PoolServer, ServerPool};
use ram_core::instance::{ProcessKey, RelaunchPolicy, WindowRect};
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockProcesses};
use ram_core::roblox::{Game, GameServer, Presence, PresenceKind, PrivateServer, User};
use ram_core::schedule::{ListOwner, PlaceEntry};
use ram_core::scripts::HostControl;
use ram_core::settings::{Colour, FavouriteGame, Session, SessionEntry, Theme};
use ram_core::traits::{
    Backup, ClientLauncher, ImportPreview, LaunchRequest, LegacyImporter, ProcessSample, Vault,
    VaultData, VaultKey,
};
use ram_core::{
    Account, AccountRecord, LaunchError, PlaceId, SecretString, StateKind, UniverseId, UserId,
    VaultError, WatchError,
};
use ram_engine::{ClientParts, Engine, Store};
use time::OffsetDateTime;

/// A file that cannot be read, with its backups.
struct Damaged(MemoryVault);

impl Vault for Damaged {
    fn needs_password(&self) -> Result<bool, VaultError> {
        Err(VaultError::Corrupt("not an account file"))
    }
    fn exists(&self) -> bool {
        true
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.0.open(key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        self.0.save(data, key)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        self.0.backups()
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.0.open_backup(name, key)
    }
}

/// Script hosts that are never running and never start.
struct NoHosts;

impl HostControl for NoHosts {
    fn running(&self, _: &Path) -> Result<bool, WatchError> {
        Ok(false)
    }
    fn start(&self, _: &Path) -> Result<(), WatchError> {
        Ok(())
    }
    fn stop(&self, _: &Path) -> Result<(), WatchError> {
        Ok(())
    }
}

/// A round shape on a colour, standing for a face.
fn fake_picture() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut pixels = Vec::new();
    for y in 0..150i32 {
        for x in 0..150i32 {
            let head = (x - 75).pow(2) + (y - 60).pow(2) < 34 * 34;
            let body = (x - 75).pow(2) + (y - 160).pow(2) < 60 * 60;
            let colour: [u8; 3] = if head || body {
                [240, 200, 150]
            } else {
                [70, 110, 190]
            };
            pixels.extend_from_slice(&colour);
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 150, 150);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(bytes)
}

struct NoImport;

impl LegacyImporter for NoImport {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Err(VaultError::Corrupt("the demo cannot read files"))
    }
}

fn fake_account(number: usize, now: OffsetDateTime) -> AccountRecord {
    let group = ["1 Main", "2 Trading", "3 Farming", "Default"][number % 4];
    let mut account = Account {
        user_id: UserId(9_000_000 + number as u64),
        username: format!("FakeUser{number:03}"),
        display_name: Some(format!("Demo Player {number:03}")),
        group: group.to_owned(),
        last_used: (!number.is_multiple_of(7))
            .then(|| now - time::Duration::hours((number * 11 % 900) as i64)),
        ..Account::default()
    };
    if number.is_multiple_of(3) {
        account.alias = format!("Sample alias {number}");
        account.description = "A made-up account for the demo.".to_owned();
        account
            .fields
            .insert("Game".to_owned(), "Fake Tycoon".to_owned());
    }
    AccountRecord {
        account,
        cookie: Some(format!("FAKE-COOKIE-{number}").into()),
        password: None,
    }
}

/// The white preset.
fn white() -> Theme {
    Theme {
        dark: false,
        background: Colour(0x00ff_ffff),
        surface: Colour(0x00f7_f7f8),
        text: Colour(0x0018_181b),
        accent: Colour(0x0018_181b),
        border: Colour(0x00dc_dce0),
    }
}

/// A fake pool that the first group spreads its accounts over.
fn grouping(data: &mut VaultData) {
    let pool = uuid::Uuid::from_u128(100);
    let server = |n: u128, name: &str, target| PoolServer {
        id: uuid::Uuid::from_u128(100 + n),
        name: name.to_owned(),
        target,
    };
    let public = JoinTarget::Place {
        place: PlaceId(7_001),
    };
    let private = JoinTarget::PrivateServer {
        place: PlaceId(7_002),
        link_code: PrivateCode("FAKE-DEMO-LINK".to_owned()),
        access_code: None,
    };
    data.grouping.pools = vec![ServerPool {
        id: pool,
        name: "Sample farm servers".to_owned(),
        servers: vec![
            server(1, "Public lobby", public),
            server(2, "Sample private one", private),
        ],
    }];
    let mut main = data.accounts.iter().filter(|r| r.account.group == "1 Main");
    let Some(first) = main.next() else {
        return;
    };
    let group = first.account.group.clone();
    data.grouping.configs = vec![GroupConfig {
        assigned: [(first.account.id, uuid::Uuid::from_u128(102))].into(),
        group,
        default_place: Some(PlaceId(7_001)),
        mode: JoinMode::Assigned,
        pool: Some(pool),
        rotation: GroupRotation {
            enabled: true,
            done_group: Some("Done".to_owned()),
        },
        ..GroupConfig::default()
    }];
}

fn fakes(count: usize, light: bool, clients: bool) -> Result<(MemoryVault, MockApi), VaultError> {
    let now = OffsetDateTime::now_utc();
    let mut data = VaultData {
        accounts: (1..=count).map(|n| fake_account(n, now)).collect(),
        ..VaultData::default()
    };
    data.settings.general.show_presence = true;
    if light {
        data.settings.theme = white();
    }
    if clients {
        client_data(&mut data);
    }
    let games: Vec<Game> = ["Example Harbour", "Sample Tycoon", "Made-up Obby"]
        .iter()
        .zip(1_u32..)
        .map(|(name, n)| Game {
            place: PlaceId(7_000 + u64::from(n)),
            universe: Some(UniverseId(8_000)),
            name: (*name).to_owned(),
            creator: Some("Fake Studio".to_owned()),
            playing: Some(u64::from(n) * 6_071),
        })
        .collect();
    data.favourites = games
        .iter()
        .map(|g| FavouriteGame {
            name: g.name.clone(),
            target: JoinTarget::Place { place: g.place },
        })
        .collect();
    for record in data.accounts.iter_mut().skip(6).step_by(17) {
        record.account.state.kind = StateKind::Done;
    }
    grouping(&mut data);
    let switch = data.schedules.switch_mut("1 Main");
    switch.enabled = true;
    let switch = data.schedules.switch_mut("2 Trading");
    switch.stopped = Some("FakeUser005: Roblox restricted it.".to_owned());
    let list = data
        .schedules
        .list_mut(&ListOwner::Group("1 Main".to_owned()));
    list.places = games
        .iter()
        .enumerate()
        .map(|(at, g)| PlaceEntry {
            target: JoinTarget::Place { place: g.place },
            done: at == 0,
        })
        .collect();
    let vault = MemoryVault::default();
    // Twice, so that there is a backup to show.
    vault.save(&data, &VaultKey::WindowsUser)?;
    vault.save(&data, &VaultKey::WindowsUser)?;
    let mut api = MockApi::default();
    if let Ok(mut private) = api.private.lock() {
        private.push(PrivateServer {
            id: Some(1),
            name: "Sample private server".to_owned(),
            owner: Some(User {
                id: UserId(9_000_001),
                name: "FakeUser001".to_owned(),
                display_name: "Demo Player 001".to_owned(),
            }),
            access_code: PrivateCode("FAKE-ACCESS".to_owned()),
            playing: 2,
            max_players: 8,
        });
    }
    if let Ok(mut games) = api.games.lock() {
        games.push(Game {
            place: PLACE,
            universe: None,
            name: "Fake Tycoon".to_owned(),
            creator: None,
            playing: None,
        });
    }
    let mut presences = Vec::new();
    for (at, record) in data.accounts.iter().enumerate() {
        let user = record.account.user_id;
        // Every thirteenth sign-in is left unknown, so it shows as expired.
        if let Some(cookie) = &record.cookie
            && at % 13 != 5
        {
            api = api.with_user(cookie.expose(), user.0, &record.account.username);
        }
        let kind = match at % 5 {
            0 => PresenceKind::InGame,
            1 => PresenceKind::Online,
            _ => PresenceKind::Offline,
        };
        presences.push(Presence {
            user,
            kind,
            place: None,
            universe: None,
            job: None,
            last_location: None,
        });
    }
    if let Ok(mut known) = api.presences.lock() {
        *known = presences;
    }
    if let Ok(mut known) = api.games.lock() {
        *known = games;
    }
    if let Ok(mut known) = api.servers.lock() {
        *known = (0..24_u32)
            .map(|n| GameServer {
                job: JobId(uuid::Uuid::from_u128(u128::from(n + 1) << 96)),
                playing: (n * 5) % 21,
                max_players: 20,
                ping_ms: Some(30 + n * 3),
                fps: None,
                player_tokens: vec![(9_000_002 + u64::from(n)).to_string()],
            })
            .collect();
    }
    Ok((vault, api))
}

/// The place of every fake client.
const PLACE: PlaceId = PlaceId(1234);

/// Starts fake processes and writes the logs a client would.
struct FakeClients {
    processes: Arc<MockProcesses>,
    logs: PathBuf,
    count: AtomicU32,
}

/// A process that started now, as Windows would number it.
fn fake_process(processes: &MockProcesses, number: u32) -> ProcessKey {
    const UNIX_FILETIME: i128 = 11_644_473_600 * 10_000_000;
    let now = OffsetDateTime::now_utc().unix_timestamp_nanos() / 100 + UNIX_FILETIME;
    let key = ProcessKey {
        pid: number,
        started: now as u64,
    };
    if let Ok(mut running) = processes.running.lock() {
        running.push(ProcessSample {
            key,
            memory_bytes: u64::from(900 + number * 7) << 20,
            cpu_percent: (number * 3 % 17) as f32,
            window_title: Some("Roblox".into()),
            is_tray: false,
            responding: Some(true),
        });
    }
    key
}

#[async_trait]
impl ClientLauncher for FakeClients {
    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        let number = 1 + self.count.fetch_add(1, Ordering::SeqCst);
        // So that the queue has a failure to show.
        if number == 4 {
            return Err(LaunchError::ClientNotFound);
        }
        let key = fake_process(&self.processes, number);
        let now = OffsetDateTime::now_utc();
        let joined = now - time::Duration::minutes(i64::from(number) * 23);
        let at = |t: OffsetDateTime| {
            format!(
                "{}T{:02}:{:02}:{:02}.000Z,1.000000,1a2b,6",
                t.date(),
                t.hour(),
                t.minute(),
                t.second()
            )
        };
        let mut text = format!(
            "{} [FLog::LogWin32BTId] websiteBTId is {}\n\
             {} [FLog::Output] ! Joining game '00000000-0000-4000-8000-000000000001' \
             place {PLACE} at 192.0.2.1\n\
             {} [FLog::Network] Replicator created: fake\n",
            at(now),
            request.tracker,
            at(joined),
            at(joined),
        );
        if number == 3 {
            text.push_str(&format!(
                "{} [FLog::Network] Disconnection Notification. Reason: 277\n",
                at(now)
            ));
        }
        let name = format!(
            "0.700.0.7000000_{}{:02}{:02}T{:02}{:02}{:02}Z_Player_{number:05X}_last.log",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        if let Err(error) = std::fs::write(self.logs.join(name), text) {
            eprintln!("could not write a fake log: {error}");
        }
        Ok(Some(key))
    }
}

/// Two sessions and settings that allow several clients.
fn client_data(data: &mut VaultData) {
    let launch = &mut data.settings.launch;
    launch.multi_instance = true;
    launch.multi_instance_risk_accepted = true;
    launch.delay = Duration::from_millis(400);
    data.settings.watch.scan_interval = Duration::from_millis(500);
    data.settings.watch.ignore_existing = false;
    data.settings.general.show_presence = false;
    if let Some(third) = data.accounts.get_mut(2) {
        third.account.relaunch = RelaunchPolicy {
            enabled: true,
            max_attempts: 5,
            cooldown: Duration::from_secs(300),
            ..RelaunchPolicy::default()
        };
    }
    let entries = |from: usize, count: usize| {
        let accounts = data.accounts.iter().skip(from).take(count);
        accounts
            .enumerate()
            .map(|(at, record)| SessionEntry {
                account: record.account.id,
                target: JoinTarget::Place { place: PLACE },
                window: Some(WindowRect {
                    x: (at % 3) as i32 * 640,
                    y: (at / 3) as i32 * 520,
                    width: 640,
                    height: 520,
                }),
                server: None,
            })
            .collect()
    };
    data.sessions = vec![
        Session {
            id: uuid::Uuid::from_u128(1),
            name: "Sample evening".to_owned(),
            entries: entries(0, 4),
            hotkey: Some("Ctrl+Alt+1".to_owned()),
            pool: Some(uuid::Uuid::from_u128(100)),
            mode: JoinMode::RoundRobin,
            rotation: Default::default(),
        },
        Session {
            id: uuid::Uuid::from_u128(2),
            name: "Sample second batch".to_owned(),
            entries: entries(6, 5),
            hotkey: None,
            pool: None,
            mode: Default::default(),
            rotation: Default::default(),
        },
    ];
}

const CLIENT_SCENES: [(Scene, &str); 5] = [
    (Scene::Accounts, "accounts-running"),
    (Scene::Running, "running"),
    (Scene::CloseAll, "close-all"),
    (Scene::Sessions, "sessions"),
    (Scene::SessionStarting, "session-starting"),
];

enum Task {
    Watch,
    Measure {
        usable: bool,
        offset: f32,
        frames: Vec<f32>,
        gaps: Vec<f32>,
        last: Instant,
        settle: u32,
    },
    Shots {
        folder: PathBuf,
        next: usize,
        since: Option<Instant>,
        asked: bool,
        screens: Vec<(Scene, &'static str)>,
    },
}

struct Demo {
    started: Instant,
    task: Task,
    /// The screen to open on the next frame.
    opening: Option<Scene>,
    size: Option<[f32; 2]>,
    zoom: Option<f32>,
}

const SCENES: [(Scene, &str); 50] = [
    (Scene::Accounts, "accounts"),
    (Scene::Details, "details"),
    (Scene::Menu, "menu"),
    (Scene::Search, "search-empty"),
    (Scene::HideNames, "hide-names"),
    (Scene::Faces, "faces"),
    (Scene::Refused, "refused"),
    (Scene::Cookie, "add-cookie"),
    (Scene::QuickLogin, "quick-login"),
    (Scene::QuickLoginConfirm, "quick-login-confirm"),
    (Scene::AddAccount, "add-account"),
    (Scene::Import, "import"),
    (Scene::Remove, "remove"),
    (Scene::General, "settings-general"),
    (Scene::MultiInstance, "settings-multi"),
    (Scene::MultiInstanceRisk, "multi-risk"),
    (Scene::LocalApi, "settings-api"),
    (Scene::Themes, "theme"),
    (Scene::LightTheme, "theme-light"),
    (Scene::Backups, "backups"),
    (Scene::Password, "password"),
    (Scene::Running, "running"),
    (Scene::CloseAll, "close-all"),
    (Scene::Sessions, "sessions"),
    (Scene::Groups, "groups"),
    (Scene::ServerPools, "server-pools"),
    (Scene::AddServer, "server-add"),
    (Scene::SessionStarting, "session-starting"),
    (Scene::Games, "games"),
    (Scene::GameServers, "games-servers"),
    (Scene::GameFind, "games-find"),
    (Scene::Tools, "tools"),
    (Scene::ToolsPassword, "tools-password"),
    (Scene::Launching, "settings-launching"),
    (Scene::Watcher, "settings-watcher"),
    (Scene::Notifications, "settings-notifications"),
    (Scene::Captcha, "settings-captcha"),
    (Scene::Proxies, "settings-proxies"),
    (Scene::Remote, "settings-remote"),
    (Scene::About, "settings-about"),
    (Scene::WindowSettings, "settings-windows"),
    (Scene::ErrorReport, "error-report"),
    (Scene::Palette, "palette"),
    (Scene::Browser, "add-browser"),
    (Scene::CopyCookie, "copy-cookie"),
    (Scene::Schedules, "schedules"),
    (Scene::Goals, "goals"),
    (Scene::Scripts, "settings-scripts"),
    (Scene::RemoveFinished, "remove-finished"),
    (Scene::RenewCode, "renew-code"),
];

/// Frames measured while scrolling.
const SAMPLES: usize = 600;

fn percentile(sorted: &[f32], part: f32) -> f32 {
    let at = ((sorted.len() as f32 - 1.0) * part).round() as usize;
    sorted.get(at).copied().unwrap_or_default()
}

fn summary(what: &str, mut seconds: Vec<f32>) {
    seconds.sort_by(f32::total_cmp);
    println!(
        "{what}: median {:.2} ms, 95th {:.2} ms, 99th {:.2} ms, worst {:.2} ms ({} frames)",
        percentile(&seconds, 0.5) * 1000.0,
        percentile(&seconds, 0.95) * 1000.0,
        percentile(&seconds, 0.99) * 1000.0,
        percentile(&seconds, 1.0) * 1000.0,
        seconds.len()
    );
}

impl Probe for Demo {
    fn frame(&mut self, report: FrameReport) -> FrameRequest {
        let mut request = FrameRequest::default();
        match &mut self.task {
            Task::Watch => {}
            Task::Measure {
                usable,
                offset,
                frames,
                gaps,
                last,
                settle,
            } => {
                // Scrolling also keeps frames coming.
                request.scroll_to = Some(*offset);
                if !*usable {
                    if report.rows > 0 {
                        *usable = true;
                        println!(
                            "usable {:.0}",
                            self.started.elapsed().as_secs_f64() * 1000.0
                        );
                    }
                } else if *settle > 0 {
                    *settle -= 1;
                } else {
                    frames.extend(report.cpu_seconds);
                    gaps.push(last.elapsed().as_secs_f32());
                    // Three rows a frame, wrapping before the end.
                    let end = (report.rows.saturating_sub(30) as f32 * 24.0).max(1.0);
                    *offset = (*offset + 72.0) % end;
                    if frames.len() >= SAMPLES {
                        println!("rows {}", report.rows);
                        summary("frame cpu time", std::mem::take(frames));
                        summary("time between frames", std::mem::take(gaps));
                        request.close = true;
                    }
                }
                *last = Instant::now();
            }
            Task::Shots {
                next,
                since,
                asked,
                screens,
                ..
            } => {
                request.scroll_to = Some(0.0);
                match since {
                    // Screens without a list are ready after a moment.
                    None if report.rows > 0 || self.started.elapsed() > Duration::from_secs(2) => {
                        *since = Some(Instant::now());
                    }
                    Some(at) if !*asked && at.elapsed() > Duration::from_millis(900) => {
                        match screens.get(*next) {
                            Some(_) => {
                                request.screenshot = true;
                                *asked = true;
                            }
                            None => request.close = true,
                        }
                    }
                    _ => {}
                }
            }
        }
        request.open = self.opening.take();
        // The zoom first: the size is given in zoomed points.
        request.zoom = self.zoom.take();
        if request.zoom.is_none() {
            request.size = self.size.take();
        }
        request
    }

    fn screenshot(&mut self, size: [usize; 2], rgba: &[u8]) {
        let Task::Shots {
            folder,
            next,
            since,
            asked,
            screens,
        } = &mut self.task
        else {
            return;
        };
        if let Some((_, name)) = screens.get(*next) {
            let mut bytes = Vec::with_capacity(8 + rgba.len());
            for side in size {
                bytes.extend_from_slice(&(side as u32).to_le_bytes());
            }
            bytes.extend_from_slice(rgba);
            let path = folder.join(format!("{name}.rgba"));
            if let Err(error) = std::fs::write(&path, bytes) {
                eprintln!("could not write {}: {error}", path.display());
            }
        }
        *next += 1;
        *asked = false;
        *since = Some(Instant::now());
        self.opening = screens.get(*next).map(|(scene, _)| *scene);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let mut count = 100;
    let mut task = Task::Watch;
    let (mut first_run, mut locked, mut checks) = (false, false, true);
    let mut damaged = false;
    let (mut light, mut size, mut zoom) = (false, None, None);
    let mut clients = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--measure" => {
                task = Task::Measure {
                    usable: false,
                    offset: 0.0,
                    frames: Vec::new(),
                    gaps: Vec::new(),
                    last: Instant::now(),
                    settle: 60,
                };
            }
            "--shots" => {
                let folder = PathBuf::from(args.next().ok_or("--shots needs a folder")?);
                std::fs::create_dir_all(&folder)?;
                task = Task::Shots {
                    folder,
                    next: 0,
                    since: None,
                    asked: false,
                    screens: SCENES.to_vec(),
                };
            }
            "--first-run" => first_run = true,
            "--locked" => locked = true,
            "--damaged" => damaged = true,
            "--no-checks" => checks = false,
            "--light" => light = true,
            "--clients" => clients = true,
            "--zoom" => zoom = Some(args.next().ok_or("--zoom needs a factor")?.parse()?),
            "--size" => {
                let text = args.next().ok_or("--size needs <w>x<h>")?;
                let (w, h) = text.split_once('x').ok_or("--size needs <w>x<h>")?;
                size = Some([w.parse()?, h.parse()?]);
            }
            number => count = number.parse()?,
        }
    }
    let runtime = tokio::runtime::Runtime::new()?;
    if let Task::Shots { screens, .. } = &mut task {
        let only = [
            (first_run, "first-run"),
            (locked, "unlock"),
            (damaged, "damaged"),
            (count == 0, "empty"),
        ];
        if clients {
            *screens = CLIENT_SCENES.to_vec();
        }
        if let Some((_, name)) = only.into_iter().find(|(on, _)| *on) {
            *screens = vec![(Scene::Accounts, name)];
        }
    }
    let (mut vault, api) = fakes(count, light, clients)?;
    if let Ok(mut picture) = api.picture.lock() {
        *picture = Some(fake_picture()?);
    }
    if first_run {
        vault = MemoryVault::default();
    } else if locked {
        vault.save(&VaultData::default(), &VaultKey::Password("demo".into()))?;
    }
    let logs = std::env::temp_dir().join(format!("suigin-demo-{}", std::process::id()));
    let engine = {
        let _inside = runtime.enter();
        let vault: Arc<dyn Vault> = if damaged {
            Arc::new(Damaged(vault))
        } else {
            Arc::new(vault)
        };
        let store = Store::new(vault);
        if clients {
            std::fs::create_dir_all(&logs)?;
            let processes = Arc::new(MockProcesses::default());
            // One that nothing here started.
            fake_process(&processes, 90);
            let parts = ClientParts {
                launcher: Arc::new(FakeClients {
                    processes: Arc::clone(&processes),
                    logs: logs.clone(),
                    count: AtomicU32::new(0),
                }),
                guard: Arc::new(MockGuard::default()),
                processes,
                log_folder: logs.clone(),
            };
            Engine::with_clients(store, Arc::new(api), Arc::new(NoImport), parts)
        } else {
            Engine::new(store, Arc::new(api), Arc::new(NoImport))
        }
    };
    let hosts = std::env::temp_dir().join(format!("suigin-demo-hosts-{}", std::process::id()));
    for folder in ["Volt/autoexec", "Volt/workspace", "Potassium/autoexec"] {
        std::fs::create_dir_all(hosts.join(folder))?;
    }
    engine.scripts_with(hosts.clone(), Arc::new(NoHosts));
    if clients {
        let engine = Arc::clone(&engine);
        runtime.spawn(async move {
            // Until the window has unlocked the accounts.
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(accounts) = engine.accounts() {
                    let target = JoinTarget::Place { place: PLACE };
                    let jobs = accounts.iter().take(4);
                    let jobs = jobs.map(|a| (a.id, target.clone())).collect();
                    if let Err(error) = engine.launch(jobs) {
                        eprintln!("could not launch: {error}");
                    }
                    return;
                }
            }
        });
    }
    // Fills the sign-in column once the window has unlocked.
    let checking = Arc::clone(&engine);
    runtime.spawn(async move {
        if !checks {
            return;
        }
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if let Ok(accounts) = checking.accounts() {
                for account in accounts {
                    let _ = checking.check_health(&[account.id]).await;
                    tokio::task::yield_now().await;
                }
                return;
            }
        }
    });
    let demo = Demo {
        started,
        task,
        opening: None,
        size,
        zoom,
    };
    ram_app::run_with(engine, runtime.handle().clone(), Some(Box::new(demo)))?;
    std::fs::remove_dir_all(&hosts)?;
    if clients {
        std::fs::remove_dir_all(&logs)?;
    }
    Ok(())
}
