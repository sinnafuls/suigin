//! The files next to `AccountData.json`: settings, theme and saved games.
//! Each is optional, and a bad one only adds a problem.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ram_core::settings::{Colour, FavouriteGame, RecentGame, RegionSettings, Settings, Theme};
use ram_core::traits::{ImportProblem, VaultData};
use ram_core::{JoinTarget, PlaceId};
use serde::Deserialize;
use serde_json::value::RawValue;
use zeroize::Zeroizing;

use crate::legacy::{join_target, problem, strip_bom};
use crate::read_bounded;

const SETTINGS: &str = "RAMSettings.ini";
const THEME: &str = "RAMTheme.ini";
const RECENT: &str = "RecentGames.json";
const FAVOURITES: &str = "FavoriteGames.json";

pub(crate) fn read(folder: &Path, data: &mut VaultData, problems: &mut Vec<ImportProblem>) {
    if let Some(bytes) = load(folder, SETTINGS, problems) {
        settings(&Ini::parse(&bytes), folder, &mut data.settings, problems);
    }
    if let Some(bytes) = load(folder, THEME, problems) {
        theme(&Ini::parse(&bytes), &mut data.settings.theme, problems);
    }
    if let Some(bytes) = load(folder, RECENT, problems) {
        data.recent = games(&bytes, RECENT, problems, recent);
    }
    if let Some(bytes) = load(folder, FAVOURITES, problems) {
        data.favourites = games(&bytes, FAVOURITES, problems, favourite);
    }
}

fn load(
    folder: &Path,
    name: &str,
    problems: &mut Vec<ImportProblem>,
) -> Option<Zeroizing<Vec<u8>>> {
    match read_bounded(&folder.join(name)) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => {
            problems.push(problem(name, "could not be read"));
            None
        }
    }
}

// ----------------------------------------------------------------------- INI

/// The original's INI dialect.
struct Ini(HashMap<(String, String), String>);

impl Ini {
    fn parse(bytes: &[u8]) -> Self {
        let text = Zeroizing::new(String::from_utf8_lossy(strip_bom(bytes)).into_owned());
        let mut values = HashMap::new();
        let mut section = None;
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = Some(match name {
                    "RBX Alt Manager" => "Roblox Account Manager",
                    other => other,
                });
            } else if let (Some(section), Some((key, value))) = (section, line.split_once('=')) {
                let (key, value) = (key.trim(), value.trim());
                // The API password is never kept.
                if !key.is_empty() && !value.is_empty() && key != "Password" {
                    values.insert((section.to_owned(), key.to_owned()), value.to_owned());
                }
            }
        }
        Self(values)
    }

    fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.0
            .get(&(section.to_owned(), key.to_owned()))
            .map(String::as_str)
    }

    fn flag(&self, section: &str, key: &str) -> Option<bool> {
        let value = self.get(section, key)?;
        if value.eq_ignore_ascii_case("true") {
            Some(true)
        } else {
            value.eq_ignore_ascii_case("false").then_some(false)
        }
    }

    fn on(&self, section: &str, key: &str) -> bool {
        self.flag(section, key) == Some(true)
    }

    /// A whole number in `0..=max`. Anything else keeps the default.
    fn number(&self, section: &str, key: &str, max: u64) -> Option<u64> {
        self.get(section, key)?.parse().ok().filter(|n| *n <= max)
    }
}

// ------------------------------------------------------------------ settings

fn set<T>(target: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *target = value;
    }
}

/// The original's default. It is plain `http`, so it is left out silently.
const ORIGINAL_LOOKUP: &str = "http://ip-api.com/json/<ip>";

fn settings(ini: &Ini, folder: &Path, out: &mut Settings, problems: &mut Vec<ImportProblem>) {
    const G: &str = "General";
    let general = &mut out.general;
    set(
        &mut general.check_for_updates,
        ini.flag(G, "CheckForUpdates"),
    );
    set(&mut general.save_passwords, ini.flag(G, "SavePasswords"));
    // Text only: the feature itself is never turned on by an import.
    if let Some(format) = ini.get(G, "ServerRegionFormat") {
        format.clone_into(&mut out.regions.format);
    }
    if let Some(address) = ini.get(G, "IPApiLink") {
        if RegionSettings::usable_address(address) {
            address.clone_into(&mut out.regions.lookup_address);
        } else if address != ORIGINAL_LOOKUP {
            problems.push(problem(
                SETTINGS,
                "the IP lookup address is not an https address with <ip> in it",
            ));
        }
    }
    set(&mut general.show_presence, ini.flag(G, "ShowPresence"));
    set(&mut general.hide_usernames, ini.flag(G, "HideUsernames"));
    set(
        &mut general.show_images,
        ini.flag(G, "DisableImages").map(|off| !off),
    );
    let recent = ini.number(G, "MaxRecentGames", 1000);
    set(&mut general.max_recent_games, recent.map(|n| n as usize));
    if ini.on(G, "DisableAgingAlert") {
        general.aging_days = None;
    }
    set(
        &mut general.developer_mode,
        ini.flag("Developer", "DevMode"),
    );

    let launch = &mut out.launch;
    // 3.7.2 replaced the delay in seconds with one in milliseconds.
    let delay = ini
        .number(G, "AccountJoinDelayMS", 3_600_000)
        .map(Duration::from_millis)
        .or_else(|| {
            ini.number(G, "AccountJoinDelay", 3600)
                .map(Duration::from_secs)
        });
    set(&mut launch.delay, delay);
    launch.max_delay = launch.max_delay.max(launch.delay);
    set(
        &mut launch.close_previous_instance,
        ini.flag(G, "AutoCloseLastProcess"),
    );
    set(&mut launch.shuffle_server, ini.flag(G, "ShuffleJobId"));
    let pages = ini.number(G, "ShufflePageCount", 100);
    set(&mut launch.shuffle_pages, pages.map(|n| n as u32));
    if ini.on(G, "UnlockFPS") {
        // The original's default cap is 120.
        let cap = ini
            .number(G, "MaxFPSValue", u64::from(u16::MAX))
            .unwrap_or(120);
        launch.fps_cap = u16::try_from(cap).ok().filter(|cap| *cap > 0);
    }
    if let Some(path) = ini.get(G, "CustomClientSettings") {
        let path = folder.join(PathBuf::from(path));
        if path.is_file() {
            launch.custom_client_settings = Some(path);
        } else {
            problems.push(problem(
                SETTINGS,
                "the custom client settings file is missing",
            ));
        }
    }

    const W: &str = "Watcher";
    let watch = &mut out.watch;
    set(
        &mut watch.ignore_existing,
        ini.flag(W, "IgnoreExistingProcesses"),
    );
    set(
        &mut watch.remember_windows,
        ini.flag(W, "SaveWindowPositions"),
    );
    let scan = ini.number(W, "ScanInterval", 3600).filter(|n| *n > 0);
    set(&mut watch.scan_interval, scan.map(Duration::from_secs));
    // The rules that close clients only ran with the watcher on.
    if ini.on(W, "Enabled") {
        set(&mut watch.close_at_home, ini.flag(W, "ExitOnBeta"));
        if ini.on(W, "ExitIfNoConnection") {
            let seconds = ini.number(W, "NoConnectionTimeout", 86_400).unwrap_or(60);
            watch.close_disconnected_after = Some(Duration::from_secs(seconds));
        }
        if ini.on(W, "CloseRbxMemory") {
            let megabytes = ini.number(W, "MemoryLowValue", 1 << 20).unwrap_or(200);
            watch.close_below_memory_mb = Some(megabytes);
        }
        if ini.on(W, "CloseRbxWindowTitle") {
            let title = ini.get(W, "ExpectedWindowTitle").unwrap_or("Roblox");
            watch.close_unless_title = Some(title.to_owned());
        }
    }

    // Seconds to minimise, minutes to close; type 1 closes all together.
    const C: &str = "AccountControl";
    if ini.on(C, "AutoMinimizeEnabled") {
        let seconds = ini
            .number(C, "AutoMinimizeInterval", 3000)
            .filter(|n| *n >= 2);
        watch.minimise_every = Some(Duration::from_secs(seconds.unwrap_or(30)));
    }
    let minutes = ini.number(C, "AutoCloseInterval", 6000).filter(|n| *n > 0);
    set(
        &mut watch.timed_close_after,
        minutes.map(|n| Duration::from_secs(n * 60)),
    );
    set(
        &mut watch.timed_close_all,
        ini.number(C, "AutoCloseType", 1).map(|n| n == 1),
    );

    let port = ini.number("WebServer", "WebServerPort", u64::from(u16::MAX));
    set(
        &mut out.api.port,
        port.and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0),
    );

    let mut left_off = |wanted: bool, detail: &str| {
        if wanted {
            problems.push(problem(SETTINGS, detail));
        }
    };
    left_off(
        ini.on(G, "EnableMultiRbx"),
        "multi-instance was on; it is left off until you turn it on and accept the risk",
    );
    left_off(
        ini.on(G, "AutoCookieRefresh"),
        "automatic cookie refresh was on; it is left off until you turn it on and accept that \
         it signs out other devices",
    );
    left_off(
        ini.on(C, "AutoCloseEnabled"),
        "closing clients on a timer was on; it is left off until you turn it on",
    );
    left_off(
        ini.on("Developer", "EnableWebServer"),
        "the local API was on; it is left off, and its password is not imported",
    );
    left_off(
        ini.on("WebServer", "AllowGetCookie"),
        "cookie access through the local API was on; it is left off",
    );
}

// --------------------------------------------------------------------- theme

fn colour(text: &str) -> Option<Colour> {
    // shortcut: HTML colour names are not read; upgrade when a user's theme
    // file has one.
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(Colour)
}

/// Only the colours with a counterpart of the same meaning.
fn theme(ini: &Ini, out: &mut Theme, problems: &mut Vec<ImportProblem>) {
    let mut read = |key: &str, target: &mut Colour| {
        let Some(text) = ini.get("Roblox Account Manager", key) else {
            return false;
        };
        let parsed = colour(text);
        match parsed {
            Some(value) => *target = value,
            None => problems.push(problem(THEME, &format!("{key} is not a #RRGGBB colour"))),
        }
        parsed.is_some()
    };
    if read("FormsBG", &mut out.background) {
        let [_, r, g, b] = out.background.0.to_be_bytes();
        // HSL lightness below one half, as the original judged it.
        out.dark = u16::from(r.max(g).max(b)) + u16::from(r.min(g).min(b)) < 255;
    }
    read("AccountsBG", &mut out.surface);
    read("FormsFG", &mut out.text);
    read("ButtonsBC", &mut out.border);
}

// --------------------------------------------------------------------- games

fn games<T>(
    bytes: &[u8],
    file: &str,
    problems: &mut Vec<ImportProblem>,
    convert: fn(OldGame) -> Option<(T, bool)>,
) -> Vec<T> {
    let Ok(list) = serde_json::from_slice::<Vec<&RawValue>>(strip_bom(bytes)) else {
        problems.push(problem(file, "not a list of games"));
        return Vec::new();
    };
    let mut games = Vec::new();
    for (index, raw) in list.into_iter().enumerate() {
        let item = format!("{file}: entry {}", index + 1);
        let parsed = raw
            .get()
            .starts_with('{')
            .then(|| serde_json::from_str(raw.get()).ok())
            .flatten();
        match parsed.and_then(convert) {
            Some((game, complete)) => {
                if !complete {
                    problems.push(problem(
                        &item,
                        "the private server entry was not understood",
                    ));
                }
                games.push(game);
            }
            None => problems.push(problem(&item, "skipped: no place ID")),
        }
    }
    games
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OldGame {
    name: Option<String>,
    #[serde(rename = "PlaceID")]
    place_id: Option<u64>,
    private_server: Option<String>,
    details: Option<Details>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Details {
    place_id: Option<u64>,
    name: Option<String>,
}

fn recent(game: OldGame) -> Option<(RecentGame, bool)> {
    let details = game.details?;
    let place = details.place_id.filter(|place| *place > 0)?;
    let recent = RecentGame {
        place: PlaceId(place),
        name: details.name.unwrap_or_default(),
        played_at: None,
    };
    Some((recent, true))
}

fn favourite(game: OldGame) -> Option<(FavouriteGame, bool)> {
    let details = game.details.as_ref();
    let place = game
        .place_id
        .or_else(|| details?.place_id)
        .filter(|place| *place > 0)?;
    let place = PlaceId(place);
    let server = game.private_server.unwrap_or_default();
    let target = join_target(place, server.trim());
    let complete = target.is_some();
    let favourite = FavouriteGame {
        name: game.name.unwrap_or_default(),
        target: target.unwrap_or(JoinTarget::Place { place }),
    };
    Some((favourite, complete))
}
