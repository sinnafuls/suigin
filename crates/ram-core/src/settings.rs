//! Settings, sessions and saved games. Contains no secrets: the webhook URL and
//! API token are kept in the vault as [`AppSecrets`].

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::account::{JoinTarget, PlaceId};
use crate::instance::WatchRules;
use crate::power::PowerSettings;
use crate::privacy::PrivacySettings;
use crate::scripts::ScriptSettings;
use crate::secret::SecretString;
use crate::system::SystemSettings;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub general: General,
    pub launch: LaunchSettings,
    pub watch: WatchRules,
    pub api: LocalApiSettings,
    pub notifications: NotificationSettings,
    pub theme: Theme,
    pub system: SystemSettings,
    pub regions: RegionSettings,
    pub scripts: ScriptSettings,
    pub captcha: CaptchaSettings,
    pub memory: MemoryScanSettings,
    pub proxies: ProxySettings,
    pub remote: RemoteSettings,
    pub unlocker: UnlockerSettings,
    pub reports: ReportSettings,
    pub privacy: PrivacySettings,
    pub power: PowerSettings,
}

/// An FPS unlocker of another maker, started while clients run. Off until the
/// notice is accepted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnlockerSettings {
    pub enabled: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub notice_accepted: bool,
    pub folder: Option<PathBuf>,
    /// The file name of the program in `folder`.
    pub program: String,
}

impl UnlockerSettings {
    pub fn on(&self) -> bool {
        self.enabled && self.notice_accepted
    }
}

/// Sending warnings and errors to an address of the user's. Off until the
/// notice is accepted. The address is a secret and lives in [`AppSecrets`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReportSettings {
    pub enabled: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub notice_accepted: bool,
}

impl ReportSettings {
    pub fn on(&self) -> bool {
        self.enabled && self.notice_accepted
    }
}

impl Settings {
    /// Turns off everything that needs its notice accepted, and forgets that it
    /// was. For settings that come from elsewhere: an import or a backup.
    pub fn leave_risky_off(&mut self) {
        self.launch.multi_instance = false;
        self.launch.multi_instance_risk_accepted = false;
        self.launch.hold_client_cookie_file = false;
        self.api.enabled = false;
        self.api.scopes.retain(|s| *s != ApiScope::ReadCookies);
        self.general.auto_refresh_cookies = false;
        self.general.auto_refresh_risk_accepted = false;
        self.general.remove_finished = false;
        self.launch.suspend_after_launch = None;
        // A program named by a file from elsewhere is not one to offer to run.
        self.launch.multi_instance_helper = None;
        self.launch.client_path = None;
        self.launch.client_path_accepted = false;
        self.launch.check_experience_ban = false;
        self.regions.enabled = false;
        self.regions.notice_accepted = false;
        self.scripts.leave_off();
        self.captcha.enabled = false;
        self.captcha.notice_accepted = false;
        self.captcha.third_party = false;
        self.captcha.third_party_notice_accepted = false;
        self.captcha.in_app = false;
        self.memory.enabled = false;
        self.memory.notice_accepted = false;
        self.proxies.enabled = false;
        self.proxies.notice_accepted = false;
        self.proxies.allow_direct_fallback = false;
        self.proxies.source = ProxySource::List;
        self.proxies.webshare_country.clear();
        self.remote.leave_off();
        // Names a program to run, as the helper above does.
        self.unlocker = UnlockerSettings::default();
        self.reports = ReportSettings::default();
        self.privacy = PrivacySettings::default();
        self.power = PowerSettings::default();
        self.system.hide_window_buttons = false;
    }
}

/// Reading the memory of clients for a few exact messages. Off until the
/// notice is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryScanSettings {
    pub enabled: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub notice_accepted: bool,
    /// Between two scans of the same client.
    pub interval: Duration,
    /// The user's own error messages, see [`crate::memory::usable_messages`].
    pub messages: Vec<String>,
}

impl MemoryScanSettings {
    pub const SHORTEST_INTERVAL: Duration = Duration::from_secs(5);

    pub fn on(&self) -> bool {
        self.enabled && self.notice_accepted
    }
}

impl Default for MemoryScanSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            notice_accepted: false,
            interval: Duration::from_secs(12),
            messages: Vec::new(),
        }
    }
}

/// Which proxy a session check goes through.
/// How the remote command channel talks to its server. See `docs/remote.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTransport {
    #[default]
    LongPoll,
    WebSocket,
    SocketIo,
}

/// What a remote command may do beyond reading names, counts and settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteScope {
    /// Add, remove and check accounts, switch them, close clients.
    Manage,
    /// Change a short list of harmless settings.
    Settings,
    /// Write and delete scripts that run in clients.
    Scripts,
    /// Read cookies.
    ReadCookies,
}

/// The remote command channel. Its token is in [`AppSecrets`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSettings {
    pub enabled: bool,
    pub transport: RemoteTransport,
    pub endpoint: String,
    /// The address the user accepted the notice for. No other is used.
    pub accepted_endpoint: Option<String>,
    pub scopes: Vec<RemoteScope>,
    /// A command may restart or shut down the PC.
    pub allow_power: bool,
}

impl RemoteSettings {
    pub fn on(&self) -> bool {
        self.enabled
            && !self.endpoint.is_empty()
            && self.accepted_endpoint.as_deref() == Some(self.endpoint.as_str())
    }

    pub fn allows(&self, scope: RemoteScope) -> bool {
        self.on() && self.scopes.contains(&scope)
    }

    pub fn leave_off(&mut self) {
        self.enabled = false;
        self.accepted_endpoint = None;
        self.scopes.clear();
        self.allow_power = false;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// Each check takes the next one.
    #[default]
    RoundRobin,
    Random,
    /// An account keeps its proxy while the app runs.
    Sticky,
}

/// Where the proxies for session checks come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxySource {
    /// The user's own list in [`AppSecrets::proxies`].
    #[default]
    List,
    /// WebShare residential: one gateway, and a session per account.
    WebShare,
}

/// Proxies for session checks only. Off until the notice is accepted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxySettings {
    pub enabled: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub notice_accepted: bool,
    pub source: ProxySource,
    pub mode: ProxyMode,
    /// Ask Roblox directly when no proxy can be reached.
    pub allow_direct_fallback: bool,
    /// Two-letter exit country for WebShare. Empty lets WebShare choose.
    pub webshare_country: String,
}

impl ProxySettings {
    pub fn on(&self) -> bool {
        self.enabled && self.notice_accepted
    }

    /// Whether `country` is empty or a two-letter code. An empty one is
    /// replaced by `us`, as the gateway needs a country before the session.
    pub fn usable_country(country: &str) -> bool {
        country.is_empty() || country.len() == 2 && country.bytes().all(|b| b.is_ascii_alphabetic())
    }
}

/// Where the game servers in the list are. Off until the notice is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RegionSettings {
    pub enabled: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub notice_accepted: bool,
    /// The lookup service: an `https` address with `<ip>` in it. There is no
    /// default.
    pub lookup_address: String,
    /// How a place is written. `<name>` stands for a field of the reply.
    pub format: String,
}

impl Default for RegionSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            notice_accepted: false,
            lookup_address: String::new(),
            // The original's default.
            format: "<city>, <countryCode>".to_owned(),
        }
    }
}

impl RegionSettings {
    pub fn on(&self) -> bool {
        self.enabled && self.notice_accepted
    }

    /// Whether `address` can be used as the lookup service.
    pub fn usable_address(address: &str) -> bool {
        address.starts_with("https://") && address.contains("<ip>")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub check_for_updates: bool,
    /// A version the user does not want to be offered.
    pub skipped_version: Option<String>,
    pub start_with_windows: bool,
    pub minimise_to_tray: bool,
    pub hide_usernames: bool,
    pub show_groups: bool,
    pub show_presence: bool,
    pub presence_interval: Duration,
    pub show_images: bool,
    pub save_passwords: bool,
    pub auto_refresh_cookies: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub auto_refresh_risk_accepted: bool,
    pub max_recent_games: usize,
    /// Accounts unused for this many days are marked. `None` turns it off.
    pub aging_days: Option<u32>,
    /// A session check calls a sign-in old after this many days. `None` turns
    /// it off. Our own choice: Roblox does not publish a lifetime.
    pub stale_days: Option<u32>,
    pub developer_mode: bool,
    /// Accounts marked as done are removed once their clients are closed and
    /// a backup is made. Asked about each time it is turned on.
    pub remove_finished: bool,
    /// A double click on an account launches it instead of editing its alias.
    pub double_click_launch: bool,
    /// Note what happened in the activity history.
    pub keep_history: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            check_for_updates: true,
            skipped_version: None,
            start_with_windows: false,
            minimise_to_tray: false,
            hide_usernames: false,
            show_groups: true,
            show_presence: true,
            presence_interval: Duration::from_secs(120),
            show_images: true,
            save_passwords: false,
            auto_refresh_cookies: false,
            auto_refresh_risk_accepted: false,
            max_recent_games: 8,
            aging_days: Some(20),
            stale_days: Some(30),
            developer_mode: false,
            remove_finished: false,
            double_click_launch: false,
            keep_history: true,
        }
    }
}

/// Which named objects to hold so that a second client can run.
/// See `docs/platform.md` section 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SingletonMode {
    #[default]
    EventName,
    MutexName,
    Both,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchSettings {
    pub delay: Duration,
    /// Upper bound when rate limits stretch the delay.
    pub max_delay: Duration,
    pub multi_instance: bool,
    pub singleton_mode: SingletonMode,
    /// Set when the user accepted the risk notice. Required for the above.
    pub multi_instance_risk_accepted: bool,
    /// Keep `RobloxCookies.dat` open so clients cannot overwrite it.
    pub hold_client_cookie_file: bool,
    pub close_previous_instance: bool,
    pub fps_cap: Option<u16>,
    pub custom_client_settings: Option<PathBuf>,
    pub shuffle_server: bool,
    pub shuffle_prefers_smallest: bool,
    pub shuffle_pages: u32,
    /// Start through the registered `roblox-player` handler, such as a
    /// bootstrapper, instead of the client itself.
    pub use_protocol_handler: bool,
    /// The least time between two launches of the same account.
    pub min_launch_gap: Option<Duration>,
    /// How long a client that was just started is held frozen, at most
    /// [`LONGEST_SUSPEND`]. Off unless chosen.
    pub suspend_after_launch: Option<Duration>,
    /// A multi-instance program of another maker that the user runs. It is
    /// checked for and started when asked, never otherwise.
    pub multi_instance_helper: Option<PathBuf>,
    /// A `RobloxPlayerBeta.exe` of the user's choice, started instead of the
    /// one found on this PC.
    pub client_path: Option<PathBuf>,
    /// Set when the user accepted the notice. Required for the above.
    pub client_path_accepted: bool,
    /// Beta: asks before a launch whether the experience banned the account.
    pub check_experience_ban: bool,
}

/// A client has a minute to read its settings file, so it is not held longer
/// than half of that.
pub const LONGEST_SUSPEND: Duration = Duration::from_secs(30);

impl Default for LaunchSettings {
    fn default() -> Self {
        Self {
            delay: Duration::from_secs(8),
            max_delay: Duration::from_secs(120),
            multi_instance: false,
            singleton_mode: SingletonMode::default(),
            multi_instance_risk_accepted: false,
            hold_client_cookie_file: false,
            close_previous_instance: true,
            fps_cap: None,
            custom_client_settings: None,
            shuffle_server: false,
            shuffle_prefers_smallest: false,
            shuffle_pages: 5,
            use_protocol_handler: false,
            min_launch_gap: None,
            suspend_after_launch: None,
            multi_instance_helper: None,
            client_path: None,
            client_path_accepted: false,
            check_experience_ban: false,
        }
    }
}

/// Permission needed by a local API route. A token holds a set of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiScope {
    ReadAccounts,
    EditAccounts,
    Launch,
    AccountActions,
    ImportAccounts,
    /// Returns cookies. Off by default and audited on every use.
    ReadCookies,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalApiSettings {
    pub enabled: bool,
    pub port: u16,
    pub scopes: Vec<ApiScope>,
    /// Offer the original's `/LaunchAccount`-style routes. The bearer token is
    /// still required.
    pub legacy_routes: bool,
}

impl Default for LocalApiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 7963,
            scopes: Vec::new(),
            legacy_routes: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    pub toast: bool,
    pub discord: bool,
    pub on_disconnect: bool,
    pub on_session_expired: bool,
    pub on_launch_failed: bool,
    pub on_watcher_closed: bool,
    pub on_rejoin_gave_up: bool,
    pub on_rotation: bool,
    pub on_group_finished: bool,
    pub on_goal_met: bool,
    pub on_security_check: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            toast: true,
            discord: false,
            on_disconnect: true,
            on_session_expired: true,
            on_launch_failed: false,
            on_watcher_closed: false,
            on_rejoin_gave_up: false,
            on_rotation: false,
            on_group_finished: false,
            on_goal_met: false,
            on_security_check: false,
        }
    }
}

/// `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Colour(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub dark: bool,
    pub background: Colour,
    pub surface: Colour,
    pub text: Colour,
    pub accent: Colour,
    pub border: Colour,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            dark: true,
            background: Colour(0x000000),
            surface: Colour(0x0b0b0c),
            text: Colour(0xf3f3f4),
            accent: Colour(0xf3f3f4),
            border: Colour(0x28282b),
        }
    }
}

/// Application-level secrets, stored in the vault.
#[derive(Clone, Debug, Default)]
pub struct AppSecrets {
    pub api_token: Option<SecretString>,
    pub discord_webhook: Option<SecretString>,
    pub completion_webhook: Option<SecretString>,
    /// Asked whether a goal is met.
    pub condition_endpoint: Option<SecretString>,
    /// Keys and addresses used only when the user enables captcha solving.
    pub yescaptcha_key: Option<SecretString>,
    pub omocaptcha_key: Option<SecretString>,
    pub third_party_solver_url: Option<SecretString>,
    pub third_party_solver_token: Option<SecretString>,
    pub status_report_url: Option<SecretString>,
    /// Where error reports go, and a bearer token for it, if it wants one.
    pub error_report_url: Option<SecretString>,
    pub error_report_token: Option<SecretString>,
    /// One proxy per line, see [`crate::proxy::parse_list`].
    pub proxies: Option<SecretString>,
    /// The WebShare API key. Never printed or shown again.
    pub webshare_api_key: Option<SecretString>,
    /// Signs this PC in to the remote command server.
    pub companion_token: Option<SecretString>,
    /// The only address that token is sent to: the one it was saved for.
    pub companion_endpoint: Option<String>,
}

/// Which image-captcha provider, if any, the user configured. Keys live in
/// [`AppSecrets`], never here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptchaProvider {
    #[default]
    None,
    YesCaptcha,
    OmoCaptcha,
}

/// Optional handling of Roblox's launch challenges. Everything here is off
/// until the user accepts the notice; solving can spend the user's provider
/// credit, and the optional third-party solver receives the account cookie.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptchaSettings {
    pub enabled: bool,
    /// Set when the user accepted the notice. Required for the above.
    pub notice_accepted: bool,
    pub solve_pow: bool,
    pub solve_captcha: bool,
    pub provider: CaptchaProvider,
    /// Sends the account session to the configured third-party URL.
    pub third_party: bool,
    pub third_party_notice_accepted: bool,
    /// Try solving inside the client's own WebView2 debug port. Unverified live.
    pub in_app: bool,
    /// Attempts per account per cycle before giving up.
    pub max_calls: u32,
    /// How long a browser challenge window may stay open.
    pub browser_timeout_seconds: u32,
}

impl Default for CaptchaSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            notice_accepted: false,
            solve_pow: true,
            solve_captcha: true,
            provider: CaptchaProvider::None,
            third_party: false,
            third_party_notice_accepted: false,
            in_app: false,
            max_calls: 2,
            browser_timeout_seconds: 300,
        }
    }
}

impl CaptchaSettings {
    pub fn on(&self) -> bool {
        self.enabled && self.notice_accepted
    }
    pub fn third_party_on(&self) -> bool {
        self.on() && self.third_party && self.third_party_notice_accepted
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FavouriteGame {
    pub name: String,
    pub target: JoinTarget,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentGame {
    pub place: PlaceId,
    pub name: String,
    #[serde(with = "time::serde::rfc3339::option", default)]
    pub played_at: Option<OffsetDateTime>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risky_features_start_off() {
        let settings = Settings::default();
        assert!(!settings.launch.multi_instance);
        assert!(!settings.launch.hold_client_cookie_file);
        assert!(!settings.api.enabled);
        assert!(settings.api.scopes.is_empty());
        assert!(!settings.regions.on());
        assert!(!settings.general.remove_finished);
        assert!(!settings.captcha.on());
        assert!(!settings.captcha.third_party_on());
        assert_eq!(settings.captcha.provider, CaptchaProvider::None);
        assert!(settings.launch.suspend_after_launch.is_none());
        assert!(settings.launch.multi_instance_helper.is_none());
        assert!(settings.launch.client_path.is_none());
        assert!(!settings.launch.client_path_accepted);
        assert!(!settings.launch.check_experience_ban);
        assert_eq!(settings.regions.lookup_address, "");
        assert_eq!(settings.unlocker, UnlockerSettings::default());
        assert!(!settings.reports.on());
        assert!(!settings.privacy.on());
        assert!(!settings.privacy.resets_install_ids());
        assert!(!settings.privacy.closes_tray());
        assert!(!settings.power.on());
        assert!(!settings.power.keep_screen_on);
        assert!(!settings.system.hide_window_buttons);
        assert!(!settings.proxies.on());
        assert_eq!(settings.proxies.source, ProxySource::List);
        assert!(settings.proxies.webshare_country.is_empty());
    }

    #[test]
    fn webshare_countries_are_empty_or_two_letters() {
        for (country, usable) in [
            ("", true),
            ("us", true),
            ("GB", true),
            ("usa", false),
            ("u1", false),
            ("us ", false),
        ] {
            assert_eq!(
                ProxySettings::usable_country(country),
                usable,
                "{country:?}"
            );
        }
    }

    #[test]
    fn leaving_the_risky_off_twice_changes_nothing_else() {
        let mut settings = Settings::default();
        settings.launch.multi_instance = true;
        settings.api.scopes = vec![ApiScope::Launch, ApiScope::ReadCookies];
        settings.regions.lookup_address = "https://lookup.example/<ip>".to_owned();
        settings.general.stale_days = None;
        settings.general.remove_finished = true;
        settings.launch.suspend_after_launch = Some(Duration::from_secs(10));
        settings.launch.check_experience_ban = true;
        settings.launch.multi_instance_helper = Some(PathBuf::from(r"C:\fake\helper.exe"));
        settings.launch.client_path = Some(PathBuf::from(r"C:\fake\RobloxPlayerBeta.exe"));
        settings.launch.client_path_accepted = true;
        settings.captcha.enabled = true;
        settings.captcha.notice_accepted = true;
        settings.captcha.third_party = true;
        settings.captcha.third_party_notice_accepted = true;
        settings.captcha.in_app = true;
        settings.memory.enabled = true;
        settings.memory.notice_accepted = true;
        settings.proxies.enabled = true;
        settings.proxies.notice_accepted = true;
        settings.proxies.allow_direct_fallback = true;
        settings.proxies.source = ProxySource::WebShare;
        settings.proxies.webshare_country = "us".to_owned();
        settings.remote.enabled = true;
        settings.remote.accepted_endpoint = Some(String::new());
        settings.remote.scopes = vec![RemoteScope::ReadCookies, RemoteScope::Manage];
        settings.remote.allow_power = true;
        settings.unlocker = UnlockerSettings {
            enabled: true,
            notice_accepted: true,
            folder: Some(PathBuf::from(r"C:\fake")),
            program: "unlocker.exe".to_owned(),
        };
        settings.reports.enabled = true;
        settings.reports.notice_accepted = true;
        settings.system.hide_window_buttons = true;
        settings.privacy.enabled = true;
        settings.privacy.notice_accepted = true;
        settings.privacy.reset_install_ids = true;
        settings.privacy.close_tray = true;
        settings.privacy.close_tray_accepted = true;
        settings.power.keep_awake = true;
        settings.power.notice_accepted = true;
        settings.leave_risky_off();
        let once = settings.clone();
        settings.leave_risky_off();
        assert_eq!(settings, once);
        assert_eq!(settings.captcha, CaptchaSettings::default());
        let mut kept = Settings::default();
        kept.api.scopes = vec![ApiScope::Launch];
        kept.regions.lookup_address = "https://lookup.example/<ip>".to_owned();
        kept.general.stale_days = None;
        assert_eq!(settings, kept);
    }

    #[test]
    fn settings_from_before_the_stale_age_keep_thirty_days() {
        let mut old = serde_json::to_value(Settings::default()).unwrap();
        old["general"].as_object_mut().unwrap().remove("stale_days");
        let settings: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(settings.general.stale_days, Some(30));
    }

    #[test]
    fn settings_from_before_server_regions_still_open() {
        let mut old = serde_json::to_value(Settings::default()).unwrap();
        old.as_object_mut().unwrap().remove("regions");
        let settings: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(settings.regions, RegionSettings::default());
    }

    #[test]
    fn settings_from_before_the_remote_channel_still_open_with_it_off() {
        let mut old = serde_json::to_value(Settings::default()).unwrap();
        old.as_object_mut().unwrap().remove("remote");
        let settings: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(settings.remote, RemoteSettings::default());
        assert!(!settings.remote.on());
    }

    #[test]
    fn lookup_addresses_are_https_with_a_place_for_the_ip() {
        for (address, usable) in [
            ("https://lookup.example/<ip>", true),
            ("https://lookup.example/?q=<ip>&x=1", true),
            ("http://lookup.example/<ip>", false),
            ("https://lookup.example/", false),
            ("lookup.example/<ip>", false),
            ("", false),
        ] {
            assert_eq!(RegionSettings::usable_address(address), usable, "{address}");
        }
    }

    #[test]
    fn settings_round_trip_and_tolerate_missing_keys() {
        let settings = Settings::default();
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), settings);
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap(), settings);
    }
}
