//! The seams between crates. Implementations live elsewhere; `mock` has
//! in-memory ones.

use std::path::Path;

use async_trait::async_trait;
use time::OffsetDateTime;

use crate::account::{
    AccountId, AccountRecord, BrowserTrackerId, Credential, JobId, JoinTarget, PlaceId, UniverseId,
    UserId,
};
use crate::challenge::{ChallengePass, ContinueResult, PowPuzzle, TicketReply};
use crate::error::{ApiError, LaunchError, VaultError, WatchError};
use crate::groups::Grouping;
use crate::history::History;
use crate::instance::{ConnectionState, ProcessKey, ProcessPriority, WindowRect};
use crate::moderation::Moderation;
use crate::privacy::{CleanOutcome, RobloxOpen};
use crate::quick_login::{LoginOffer, OfferStatus, PendingApproval, QuickLoginCode};
use crate::roblox::{
    FollowPrivacy, Game, GameServer, JoinProbe, NewLogin, Outfit, Page, Picture, PinState,
    Presence, PrivateServer, ServerOrder, User, WearResult,
};
use crate::schedule::Schedules;
use crate::secret::SecretString;
use crate::settings::{
    AppSecrets, FavouriteGame, LaunchSettings, RecentGame, Settings, SingletonMode,
};

type ApiResult<T> = Result<T, ApiError>;

// ---------------------------------------------------------------- Roblox web

/// Told when Roblox replaces an account's cookie on any response. The new value
/// must be saved at once, because the old one may already be dead.
pub trait CookieSink: Send + Sync {
    /// `sent` is the cookie of the request whose reply brought the new one. A
    /// reply that arrives after a newer sign-in must not replace it.
    fn cookie_rotated(&self, account: AccountId, sent: &SecretString, cookie: SecretString);
}

#[async_trait]
pub trait AuthApi: Send + Sync {
    /// The user behind a cookie, and the cookie to use from now on: Roblox may
    /// replace it during the check. `SessionExpired` when it no longer works.
    async fn validate(&self, cookie: &SecretString) -> ApiResult<NewLogin>;
    /// [`Self::validate`] along `route`, one entry after the other until one
    /// reaches Roblox. An entry is a proxy address, or `None` for the ordinary
    /// way. Used for session checks only.
    async fn validate_via(
        &self,
        cookie: &SecretString,
        route: &[Option<SecretString>],
    ) -> ViaProxies;
    /// A one-use ticket for starting a client. Ask for it just before use.
    async fn auth_ticket(&self, who: &Credential) -> ApiResult<SecretString>;
    /// Signs out every other session and returns the replacement cookie.
    async fn sign_out_others(&self, who: &Credential) -> ApiResult<SecretString>;
    /// Why Roblox restricts the account. Fields it did not give, or gave in a
    /// form not understood, are `None`.
    async fn moderation(&self, who: &Credential) -> ApiResult<Moderation>;
}

/// The answer of [`AuthApi::validate_via`].
pub struct ViaProxies {
    /// `Network` when no entry of the route reached Roblox.
    pub answer: ApiResult<NewLogin>,
    /// The places in the route whose proxy could not be used.
    pub failed: Vec<usize>,
}

/// WebShare residential settings, read from the user's API key. The password
/// is a secret and is never logged or shown.
#[derive(Clone, Debug)]
pub struct WebShareConfig {
    pub username: String,
    pub password: SecretString,
    /// Available exit countries, lower case.
    pub countries: Vec<String>,
}

/// Reads the WebShare residential configuration. Used for session checks only.
#[async_trait]
pub trait WebShareApi: Send + Sync {
    /// `key` is the WebShare API key. Errors never quote it.
    async fn config(&self, key: &SecretString) -> ApiResult<WebShareConfig>;
}

/// Launch challenges. Used only when the user turned solving on. The formats
/// are unverified on live Roblox (docs/roblox-api.md).
#[async_trait]
pub trait ChallengeApi: Send + Sync {
    /// Like [`AuthApi::auth_ticket`], keeping what a challenge said. `pass`
    /// sends a completed challenge along with the request.
    async fn ticket_or_challenge(
        &self,
        who: &Credential,
        pass: Option<&ChallengePass>,
    ) -> ApiResult<TicketReply>;
    async fn pow_puzzle(&self, who: &Credential, session: &SecretString) -> ApiResult<PowPuzzle>;
    /// The redemption token, or `None` when the answer was not accepted.
    async fn pow_answer(
        &self,
        who: &Credential,
        session: &SecretString,
        solution: &str,
    ) -> ApiResult<Option<SecretString>>;
    async fn continue_challenge(
        &self,
        who: &Credential,
        id: &SecretString,
        kind: &str,
        metadata: &SecretString,
    ) -> ApiResult<ContinueResult>;
}

#[async_trait]
pub trait QuickLoginApi: Send + Sync {
    async fn look_up(&self, who: &Credential, code: QuickLoginCode) -> ApiResult<PendingApproval>;
    async fn approve(&self, who: &Credential, approval: PendingApproval) -> ApiResult<()>;

    async fn create_offer(&self) -> ApiResult<LoginOffer>;
    async fn poll_offer(&self, offer: &LoginOffer) -> ApiResult<OfferStatus>;
    async fn cancel_offer(&self, offer: LoginOffer) -> ApiResult<()>;
    async fn redeem_offer(&self, offer: LoginOffer) -> ApiResult<NewLogin>;
}

#[async_trait]
pub trait UsersApi: Send + Sync {
    async fn find_user(&self, name: &str) -> ApiResult<User>;
    /// The ban flag of the public profile, `None` when Roblox does not give it.
    async fn is_banned(&self, user: UserId) -> ApiResult<Option<bool>>;
    /// Any number of users; the implementation batches.
    async fn presence(
        &self,
        who: Option<&Credential>,
        users: &[UserId],
    ) -> ApiResult<Vec<Presence>>;
    async fn headshot_url(&self, user: UserId) -> ApiResult<Option<String>>;
    /// Addresses of pictures, for any number of them. One that is missing from
    /// the answer is not ready yet or does not exist.
    async fn picture_urls(&self, wanted: &[Picture]) -> ApiResult<Vec<(Picture, String)>>;
    /// Downloads a picture from an address `picture_urls` gave. The bytes come
    /// from the network: decode them with limits.
    async fn picture(&self, url: &str) -> ApiResult<Vec<u8>>;
}

#[async_trait]
pub trait GamesApi: Send + Sync {
    async fn search(&self, query: &str, cursor: Option<&str>) -> ApiResult<Page<Game>>;
    async fn game(&self, who: Option<&Credential>, place: PlaceId) -> ApiResult<Game>;
    async fn universe_of(&self, place: PlaceId) -> ApiResult<UniverseId>;
    async fn places_in(&self, universe: UniverseId, cursor: Option<&str>) -> ApiResult<Page<Game>>;
    async fn servers(
        &self,
        who: Option<&Credential>,
        place: PlaceId,
        order: ServerOrder,
        cursor: Option<&str>,
    ) -> ApiResult<Page<GameServer>>;
    async fn private_servers(
        &self,
        who: &Credential,
        place: PlaceId,
        cursor: Option<&str>,
    ) -> ApiResult<Page<PrivateServer>>;
    /// Asks for one private server of the game at a price of 0 Robux. Nothing
    /// else is ever offered, so a game that charges refuses. Never repeated: an
    /// error other than a refusal may still have made the server.
    async fn create_private_server(
        &self,
        who: &Credential,
        universe: UniverseId,
        name: &str,
    ) -> ApiResult<()>;
    /// Makes a new join code for a private server of the account, so that old
    /// links stop working. Returns the new link or code when the reply has one.
    async fn renew_join_code(
        &self,
        who: &Credential,
        server: u64,
    ) -> ApiResult<Option<SecretString>>;
    async fn probe_server(
        &self,
        who: &Credential,
        place: PlaceId,
        job: JobId,
    ) -> ApiResult<JoinProbe>;
    /// Whether the experience of this place banned the account: the reason it
    /// gave, maybe empty. `None` when nothing in the reply says so.
    async fn experience_ban(&self, who: &Credential, place: PlaceId) -> ApiResult<Option<String>>;
    /// Fills in the access code of a private server target, or resolves a
    /// share link. Other targets come back unchanged.
    async fn resolve_target(&self, who: &Credential, target: JoinTarget) -> ApiResult<JoinTarget>;
    /// The server a user is in, by matching their headshot against the
    /// server's player tokens. `None` when no page has them.
    async fn find_player(
        &self,
        who: Option<&Credential>,
        place: PlaceId,
        user: UserId,
    ) -> ApiResult<Option<GameServer>>;
}

#[async_trait]
pub trait AccountActionsApi: Send + Sync {
    async fn pin_state(&self, who: &Credential) -> ApiResult<PinState>;
    async fn unlock_pin(&self, who: &Credential, pin: &SecretString) -> ApiResult<()>;
    /// Returns the replacement cookie when Roblox sends one.
    async fn change_password(
        &self,
        who: &Credential,
        current: &SecretString,
        new: &SecretString,
    ) -> ApiResult<Option<SecretString>>;
    async fn change_email(
        &self,
        who: &Credential,
        password: &SecretString,
        email: &str,
    ) -> ApiResult<()>;
    async fn set_follow_privacy(&self, who: &Credential, value: FollowPrivacy) -> ApiResult<()>;
    async fn set_display_name(
        &self,
        who: &Credential,
        user: UserId,
        display_name: &str,
    ) -> ApiResult<()>;
    async fn send_friend_request(&self, who: &Credential, to: UserId) -> ApiResult<()>;
    async fn set_blocked(&self, who: &Credential, user: UserId, blocked: bool) -> ApiResult<()>;
    async fn blocked_users(&self, who: &Credential) -> ApiResult<Vec<User>>;
    async fn outfits(&self, user: UserId) -> ApiResult<Vec<Outfit>>;
    async fn wear_outfit(&self, who: &Credential, outfit: u64) -> ApiResult<WearResult>;
}

/// The whole web client.
pub trait RobloxApi:
    AuthApi + QuickLoginApi + UsersApi + GamesApi + AccountActionsApi + ChallengeApi + WebShareApi
{
}
impl<
    T: ChallengeApi + AuthApi + QuickLoginApi + UsersApi + GamesApi + AccountActionsApi + WebShareApi,
> RobloxApi for T
{
}

// -------------------------------------------------------------------- storage

/// Everything the vault keeps.
#[derive(Clone, Debug, Default)]
pub struct VaultData {
    /// In display order.
    pub accounts: Vec<AccountRecord>,
    pub favourites: Vec<FavouriteGame>,
    pub recent: Vec<RecentGame>,
    pub settings: Settings,
    pub secrets: AppSecrets,
    pub schedules: Schedules,
    pub grouping: Grouping,
    pub history: History,
    /// Read from an older layout that the next save replaces. Not saved.
    pub converted: bool,
}

#[derive(Clone, Debug)]
pub enum VaultKey {
    /// DPAPI, for the current Windows user only.
    WindowsUser,
    Password(SecretString),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    /// File name inside the backup folder.
    pub name: String,
    pub taken_at: OffsetDateTime,
    pub bytes: u64,
}

/// Blocking. Call it from a blocking task, never from the UI thread.
pub trait Vault: Send + Sync {
    fn exists(&self) -> bool;
    /// Whether opening needs [`VaultKey::Password`].
    fn needs_password(&self) -> Result<bool, VaultError>;
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError>;
    /// Atomic, verified by reading back, and keeps the previous version as a
    /// backup. An empty account list is saved like any other.
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError>;
    /// Like [`Vault::save`], for a change that is not worth a backup: it must
    /// not push older versions out.
    fn save_progress(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        self.save(data, key)
    }
    /// Writes these records to a portable file, encrypted under `password`. A
    /// file that is not an earlier export is never written over.
    fn write_export(
        &self,
        _file: &Path,
        _records: &[AccountRecord],
        _password: &SecretString,
    ) -> Result<(), VaultError> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
    }
    /// Reads a file written by [`Vault::write_export`].
    fn read_export(
        &self,
        _file: &Path,
        _password: &SecretString,
    ) -> Result<Vec<AccountRecord>, VaultError> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
    }
    /// Newest first.
    fn backups(&self) -> Result<Vec<Backup>, VaultError>;
    /// Keeps a backup out of the ordinary rotation, under a new name. For the
    /// one made before accounts are removed. The default is for a vault that
    /// never rotates.
    fn pin_backup(&self, _name: &str) -> Result<(), VaultError> {
        Ok(())
    }
    /// Reads a backup without changing the live file.
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError>;
    /// Makes a backup the live file. A live file that is there is moved aside
    /// under a new name, never deleted, and no backup is pushed out.
    fn recover(&self, _name: &str, _key: &VaultKey) -> Result<(), VaultError> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
    }
    /// Moves the live file and all backups out of the way, deleting nothing, so
    /// that the next start is a first run.
    fn set_aside(&self) -> Result<(), VaultError> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported).into())
    }
    /// Seals every backup under `new`, keeping names and order. Returns the
    /// names of those left as they were.
    fn reseal_backups(&self, _old: &VaultKey, _new: &VaultKey) -> Result<Vec<String>, VaultError> {
        Ok(self.backups()?.into_iter().map(|b| b.name).collect())
    }
}

/// What an import would bring in. Nothing is saved until the user agrees.
#[derive(Debug, Default)]
pub struct ImportPreview {
    pub data: VaultData,
    pub problems: Vec<ImportProblem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportProblem {
    /// File name and, for accounts, the username. Never a secret.
    pub item: String,
    pub detail: String,
}

/// Reads files of the original app. Never writes to them.
pub trait LegacyImporter: Send + Sync {
    fn needs_password(&self, account_file: &Path) -> Result<bool, VaultError>;
    /// `account_file` is an `AccountData.json` or one of its backups. Settings,
    /// games and theme are read from the same folder when present.
    fn preview(
        &self,
        account_file: &Path,
        password: Option<&SecretString>,
    ) -> Result<ImportPreview, VaultError>;
}

// ------------------------------------------------------------------ launching

/// One client start. `ticket` is spent by it.
#[derive(Debug)]
pub struct LaunchRequest {
    pub account: AccountId,
    pub target: JoinTarget,
    pub ticket: SecretString,
    pub tracker: BrowserTrackerId,
    pub fps_cap: Option<u16>,
    pub priority: ProcessPriority,
}

#[async_trait]
pub trait ClientLauncher: Send + Sync {
    /// Starts a client. `None` when a bootstrapper took over, in which case the
    /// watcher finds the process by tracker ID.
    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError>;
    /// Called with the current settings at start and after every change.
    fn configure(&self, _settings: &LaunchSettings) {}
    /// After each look at the clients: puts back what a launch changed once it
    /// can no longer be written over. May block.
    fn settle(&self, _clients_running: bool) {}
    /// Takes accounts out of Roblox's local files. `open` is asked while no
    /// launch can begin, and nothing is touched unless nothing runs. May block.
    fn clean_traces(&self, _install_ids: bool, _open: &dyn Fn() -> RobloxOpen) -> CleanOutcome {
        CleanOutcome::Busy
    }
}

/// Holds Roblox's singleton names from our own process. Dropping it releases
/// them. Never touches another process.
pub trait SingletonGuard: Send + Sync {
    /// `SingletonHeld` when Roblox or its tray process already has a name.
    fn hold(&self, mode: SingletonMode) -> Result<(), LaunchError>;
    fn release(&self);
    fn is_held(&self) -> bool;
}

// ------------------------------------------------------------------- watching

/// A client process as the OS sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessSample {
    pub key: ProcessKey,
    pub memory_bytes: u64,
    pub cpu_percent: f32,
    pub window_title: Option<String>,
    /// `--launch-to-tray` helper. Never close it: that breaks later launches.
    pub is_tray: bool,
    /// Whether the window answers Windows. `None` when there is no window.
    pub responding: Option<bool>,
}

/// OS access to client processes. Uses limited query rights only: it never
/// reads or writes another process's memory.
pub trait ProcessControl: Send + Sync {
    fn list(&self) -> Result<Vec<ProcessSample>, WatchError>;
    /// What of Roblox runs. A process that cannot be identified counts as a
    /// client.
    fn roblox_open(&self) -> Result<RobloxOpen, WatchError>;
    /// Ends Roblox's idle tray processes, unless a client runs too. May block.
    fn close_tray(&self) -> Result<(), WatchError>;
    /// Asks the window to close, then ends the process if it stays open.
    fn close(&self, process: ProcessKey) -> Result<(), WatchError>;
    /// Ends the process at once, without asking its window: for a stop the
    /// user asked for. Roblox's tray process is still left alone.
    fn kill(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.close(process)
    }
    /// Stops every thread of the process until [`Self::resume`].
    fn suspend(&self, process: ProcessKey) -> Result<(), WatchError>;
    fn resume(&self, process: ProcessKey) -> Result<(), WatchError>;
    /// Whether a program started from exactly this file is running.
    fn runs(&self, program: &Path) -> Result<bool, WatchError>;
    /// Starts a program the user chose, and leaves it on its own.
    fn start(&self, program: &Path) -> Result<(), WatchError>;
    fn set_priority(
        &self,
        process: ProcessKey,
        priority: ProcessPriority,
    ) -> Result<(), WatchError>;
    fn window_rect(&self, process: ProcessKey) -> Result<WindowRect, WatchError>;
    fn move_window(&self, process: ProcessKey, rect: WindowRect) -> Result<(), WatchError>;
    fn focus(&self, process: ProcessKey) -> Result<(), WatchError>;
    fn minimise(&self, process: ProcessKey) -> Result<(), WatchError>;
    /// Work areas of all monitors, primary first.
    fn monitors(&self) -> Result<Vec<WindowRect>, WatchError>;
    /// Percentage of the PC's physical memory in use.
    fn memory_load(&self) -> Result<u8, WatchError>;
}

/// What a client's log says so far.
#[derive(Clone, Debug, PartialEq)]
pub struct LogState {
    pub tracker: Option<BrowserTrackerId>,
    pub connection: ConnectionState,
    pub place: Option<PlaceId>,
    pub universe: Option<UniverseId>,
    pub job: Option<JobId>,
    pub joined_at: Option<OffsetDateTime>,
    /// A game was joined at some point, even if the client has left it since.
    pub joined: bool,
    /// Roblox did not accept the client's sign-in, so it quit by itself.
    pub sign_in_failed: bool,
    /// The HTTP status of the last failed sign-in request.
    pub sign_in_status: Option<u16>,
}
