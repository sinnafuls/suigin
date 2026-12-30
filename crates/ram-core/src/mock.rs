//! In-memory implementations of the traits, for tests.
//!
//! [`MockApi`] answers from its public state. Push errors onto `failures` to
//! make the next calls fail, one error per call, and read `calls` to see what
//! was asked.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use time::OffsetDateTime;

use crate::RedactedBody;
use crate::account::AccountRecord;
use crate::account::{
    AccountId, Credential, JobId, JoinTarget, PlaceId, PrivateCode, UniverseId, UserId,
};
use crate::challenge::{Challenge, ChallengePass, ContinueResult, PowPuzzle, TicketReply};
use crate::error::{ApiError, LaunchError, NetworkFailure, VaultError, WatchError};
use crate::instance::{ProcessKey, ProcessPriority, WindowRect};
use crate::memory::{Marker, MemoryScanner, ScanResult};
use crate::moderation::Moderation;
use crate::privacy::RobloxOpen;
use crate::quick_login::{DeviceInfo, LoginOffer, OfferStatus, PendingApproval, QuickLoginCode};
use crate::roblox::{
    FollowPrivacy, Game, GameServer, JoinProbe, NewLogin, Outfit, Page, Picture, PinState,
    Presence, PrivateServer, ServerOrder, User, WearResult,
};
use crate::secret::SecretString;
use crate::settings::SingletonMode;
use crate::traits::{
    AccountActionsApi, AuthApi, Backup, ChallengeApi, ClientLauncher, CookieSink, GamesApi,
    LaunchRequest, ProcessControl, ProcessSample, QuickLoginApi, SingletonGuard, UsersApi, Vault,
    VaultData, VaultKey, ViaProxies, WebShareApi, WebShareConfig,
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type ApiResult<T> = Result<T, ApiError>;

#[derive(Default)]
pub struct MockApi {
    /// Users by cookie. A cookie that is not here counts as expired.
    pub users: Mutex<HashMap<String, User>>,
    pub games: Mutex<Vec<Game>>,
    /// How many times `servers` still says there is another page.
    pub more_pages: Mutex<u32>,
    /// What `experience_ban` answers.
    pub banned: Mutex<Option<String>>,
    /// What `moderation` answers.
    pub notice: Mutex<Moderation>,
    /// The users `is_banned` says are banned.
    pub public_bans: Mutex<HashSet<u64>>,
    /// The next `experience_ban` is rate limited for this long.
    pub ban_limit: Mutex<Option<std::time::Duration>>,
    /// The next `experience_ban` meets a security check.
    pub ban_challenge: Mutex<bool>,
    pub private: Mutex<Vec<PrivateServer>>,
    pub servers: Mutex<Vec<GameServer>>,
    pub presences: Mutex<Vec<Presence>>,
    /// The bytes of every picture.
    pub picture: Mutex<Option<Vec<u8>>>,
    pub offer_states: Mutex<VecDeque<OfferStatus>>,
    pub failures: Mutex<VecDeque<ApiError>>,
    /// Challenges the next ticket requests meet, one per request.
    pub challenges: Mutex<VecDeque<Challenge>>,
    /// What the next continued challenges answer. `Done` when empty.
    pub continued: Mutex<VecDeque<ContinueResult>>,
    /// Replaces the cookie of the next successful `validate`.
    pub rotate_on_validate: Mutex<Option<SecretString>>,
    pub calls: Mutex<Vec<&'static str>>,
    /// The routes `validate_via` was given.
    pub routes: Mutex<Vec<Vec<Option<String>>>>,
    /// Proxy addresses that cannot be reached.
    pub dead_proxies: Mutex<HashSet<String>>,
    /// The `validate` calls in flight, and the most there have been at once.
    pub validating: Mutex<(usize, usize)>,
    /// The address `probe_server` answers with, per server.
    pub addresses: Mutex<HashMap<JobId, IpAddr>>,
    /// The `probe_server` calls in flight, and the most there have been at once.
    pub probing: Mutex<(usize, usize)>,
    /// What WebShare's config endpoint answers. `None` means it fails.
    pub webshare: Mutex<Option<WebShareConfig>>,
}

impl MockApi {
    pub fn with_user(self, cookie: &str, id: u64, name: &str) -> Self {
        let user = User {
            id: UserId(id),
            name: name.to_owned(),
            display_name: name.to_owned(),
        };
        lock(&self.users).insert(cookie.to_owned(), user);
        self
    }

    pub fn fail_next(&self, error: ApiError) {
        lock(&self.failures).push_back(error);
    }

    pub fn calls(&self) -> Vec<&'static str> {
        lock(&self.calls).clone()
    }

    fn call(&self, name: &'static str) -> ApiResult<()> {
        lock(&self.calls).push(name);
        lock(&self.failures).pop_front().map_or(Ok(()), Err)
    }

    fn call_as(&self, name: &'static str, cookie: &SecretString) -> ApiResult<User> {
        self.call(name)?;
        lock(&self.users)
            .get(cookie.expose())
            .cloned()
            .ok_or(ApiError::SessionExpired)
    }

    fn find_game(&self, place: PlaceId) -> ApiResult<Game> {
        lock(&self.games)
            .iter()
            .find(|game| game.place == place)
            .cloned()
            .ok_or(ApiError::NotFound)
    }
}

async fn yield_once() {
    let mut yielded = false;
    std::future::poll_fn(|context| {
        if std::mem::replace(&mut yielded, true) {
            return std::task::Poll::Ready(());
        }
        context.waker().wake_by_ref();
        std::task::Poll::Pending
    })
    .await;
}

/// The puzzle is made up: 2^(2^3) mod 253 is 3.
#[async_trait]
impl ChallengeApi for MockApi {
    async fn ticket_or_challenge(
        &self,
        who: &Credential,
        _pass: Option<&ChallengePass>,
    ) -> ApiResult<TicketReply> {
        self.call_as("ticket_or_challenge", &who.cookie)?;
        Ok(match lock(&self.challenges).pop_front() {
            Some(challenge) => TicketReply::Challenge(challenge),
            None => TicketReply::Ticket("FAKE-TICKET".into()),
        })
    }

    async fn pow_puzzle(&self, who: &Credential, _session: &SecretString) -> ApiResult<PowPuzzle> {
        self.call_as("pow_puzzle", &who.cookie)?;
        Ok(PowPuzzle {
            puzzle_type: "1".to_owned(),
            artifacts: r#"{"N":"253","A":2,"T":3}"#.to_owned(),
        })
    }

    async fn pow_answer(
        &self,
        who: &Credential,
        _session: &SecretString,
        solution: &str,
    ) -> ApiResult<Option<SecretString>> {
        self.call_as("pow_answer", &who.cookie)?;
        Ok((solution == "3").then(|| "FAKE-REDEMPTION".into()))
    }

    async fn continue_challenge(
        &self,
        who: &Credential,
        _id: &SecretString,
        _kind: &str,
        _metadata: &SecretString,
    ) -> ApiResult<ContinueResult> {
        self.call_as("continue_challenge", &who.cookie)?;
        Ok(lock(&self.continued)
            .pop_front()
            .unwrap_or(ContinueResult::Done))
    }
}

#[async_trait]
impl AuthApi for MockApi {
    async fn moderation(&self, _who: &Credential) -> ApiResult<Moderation> {
        // A restricted cookie is no user's, so it is not looked up.
        self.call("moderation")?;
        Ok(lock(&self.notice).clone())
    }

    async fn validate(&self, cookie: &SecretString) -> ApiResult<NewLogin> {
        {
            let mut busy = lock(&self.validating);
            busy.0 += 1;
            busy.1 = busy.1.max(busy.0);
        }
        // Lets others begin, so that calls made together overlap.
        for _ in 0..8 {
            yield_once().await;
        }
        lock(&self.validating).0 -= 1;
        let user = self.call_as("validate", cookie)?;
        let cookie = lock(&self.rotate_on_validate)
            .take()
            .unwrap_or_else(|| cookie.clone());
        lock(&self.users).insert(cookie.expose().clone(), user.clone());
        Ok(NewLogin { user, cookie })
    }
    async fn validate_via(
        &self,
        cookie: &SecretString,
        route: &[Option<SecretString>],
    ) -> ViaProxies {
        let shown = route
            .iter()
            .map(|hop| hop.as_ref().map(|u| u.expose().clone()));
        lock(&self.routes).push(shown.collect());
        let mut failed = Vec::new();
        for (at, hop) in route.iter().enumerate() {
            let dead = hop.as_ref().is_some_and(|url| {
                let dead = lock(&self.dead_proxies);
                dead.contains(url.expose()) || dead.contains("*")
            });
            if !dead {
                let answer = self.validate(cookie).await;
                if matches!(answer, Err(ApiError::Network(_))) && hop.is_some() {
                    failed.push(at);
                }
                return ViaProxies { answer, failed };
            }
            failed.push(at);
        }
        ViaProxies {
            answer: Err(ApiError::Network(NetworkFailure::Connect)),
            failed,
        }
    }
    async fn auth_ticket(&self, who: &Credential) -> ApiResult<SecretString> {
        self.call_as("auth_ticket", &who.cookie)?;
        if let Some(challenge) = lock(&self.challenges).pop_front() {
            let kind = Some(challenge.kind);
            return Err(ApiError::ChallengeRequired { kind });
        }
        Ok("FAKE-TICKET".into())
    }
    async fn sign_out_others(&self, who: &Credential) -> ApiResult<SecretString> {
        let user = self.call_as("sign_out_others", &who.cookie)?;
        let fresh = format!("{}-rotated", who.cookie.expose());
        let mut users = lock(&self.users);
        users.remove(who.cookie.expose());
        users.insert(fresh.clone(), user);
        Ok(fresh.into())
    }
}

#[async_trait]
impl WebShareApi for MockApi {
    async fn config(&self, key: &SecretString) -> ApiResult<WebShareConfig> {
        self.call("webshare_config")?;
        if key.expose().is_empty() {
            return Err(ApiError::InvalidInput(
                "WebShare did not accept that API key.",
            ));
        }
        lock(&self.webshare).clone().ok_or(ApiError::InvalidInput(
            "WebShare did not accept that API key.",
        ))
    }
}

#[async_trait]
impl QuickLoginApi for MockApi {
    async fn look_up(&self, who: &Credential, code: QuickLoginCode) -> ApiResult<PendingApproval> {
        self.call_as("look_up", &who.cookie)?;
        let device = DeviceInfo {
            device: Some("Fake device".to_owned()),
            location: Some("Nowhere".to_owned()),
        };
        Ok(PendingApproval::from_lookup(code, device))
    }
    async fn approve(&self, who: &Credential, _approval: PendingApproval) -> ApiResult<()> {
        self.call_as("approve", &who.cookie).map(drop)
    }
    async fn create_offer(&self) -> ApiResult<LoginOffer> {
        self.call("create_offer")?;
        Ok(LoginOffer {
            code: QuickLoginCode::parse("FAKE12")?,
            private_key: "FAKE-KEY".into(),
            expires_at: OffsetDateTime::now_utc() + time::Duration::minutes(5),
        })
    }
    /// Pops `offer_states`; `Created` once that is empty.
    async fn poll_offer(&self, _offer: &LoginOffer) -> ApiResult<OfferStatus> {
        self.call("poll_offer")?;
        Ok(lock(&self.offer_states)
            .pop_front()
            .unwrap_or(OfferStatus::Created))
    }
    async fn cancel_offer(&self, _offer: LoginOffer) -> ApiResult<()> {
        self.call("cancel_offer")
    }
    async fn redeem_offer(&self, _offer: LoginOffer) -> ApiResult<NewLogin> {
        self.call("redeem_offer")?;
        let user = User {
            id: UserId(999),
            name: "quick_login_user".to_owned(),
            display_name: "Quick Login User".to_owned(),
        };
        lock(&self.users).insert("FAKE-COOKIE-QUICK".to_owned(), user.clone());
        Ok(NewLogin {
            user,
            cookie: "FAKE-COOKIE-QUICK".into(),
        })
    }
}

#[async_trait]
impl UsersApi for MockApi {
    async fn is_banned(&self, user: UserId) -> ApiResult<Option<bool>> {
        self.call("is_banned")?;
        Ok(Some(lock(&self.public_bans).contains(&user.0)))
    }

    async fn find_user(&self, name: &str) -> ApiResult<User> {
        self.call("find_user")?;
        lock(&self.users)
            .values()
            .find(|user| user.name.eq_ignore_ascii_case(name))
            .cloned()
            .ok_or(ApiError::NotFound)
    }
    async fn presence(
        &self,
        who: Option<&Credential>,
        users: &[UserId],
    ) -> ApiResult<Vec<Presence>> {
        match who {
            Some(who) => drop(self.call_as("presence", &who.cookie)?),
            None => {
                self.call("presence")?;
                return Err(ApiError::Unexpected {
                    status: 401,
                    body: RedactedBody::new("", &[]),
                });
            }
        }
        Ok(lock(&self.presences)
            .iter()
            .filter(|presence| users.contains(&presence.user))
            .cloned()
            .collect())
    }
    async fn headshot_url(&self, _user: UserId) -> ApiResult<Option<String>> {
        self.call("headshot_url")?;
        Ok(None)
    }
    /// Every picture has the address `fake:picture`.
    async fn picture_urls(&self, wanted: &[Picture]) -> ApiResult<Vec<(Picture, String)>> {
        self.call("picture_urls")?;
        let urls = wanted.iter().map(|of| (*of, "fake:picture".to_owned()));
        Ok(urls.collect())
    }
    async fn picture(&self, _url: &str) -> ApiResult<Vec<u8>> {
        self.call("picture")?;
        lock(&self.picture).clone().ok_or(ApiError::NotFound)
    }
}

#[async_trait]
impl GamesApi for MockApi {
    async fn search(&self, query: &str, _cursor: Option<&str>) -> ApiResult<Page<Game>> {
        self.call("search")?;
        let query = query.to_lowercase();
        let items = lock(&self.games)
            .iter()
            .filter(|game| game.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        Ok(Page { items, next: None })
    }
    async fn game(&self, _who: Option<&Credential>, place: PlaceId) -> ApiResult<Game> {
        self.call("game")?;
        self.find_game(place)
    }
    async fn universe_of(&self, place: PlaceId) -> ApiResult<UniverseId> {
        self.call("universe_of")?;
        self.find_game(place)?.universe.ok_or(ApiError::NotFound)
    }
    async fn places_in(
        &self,
        universe: UniverseId,
        _cursor: Option<&str>,
    ) -> ApiResult<Page<Game>> {
        self.call("places_in")?;
        let items = lock(&self.games)
            .iter()
            .filter(|game| game.universe == Some(universe))
            .cloned()
            .collect();
        Ok(Page { items, next: None })
    }
    async fn servers(
        &self,
        _who: Option<&Credential>,
        _place: PlaceId,
        order: ServerOrder,
        _cursor: Option<&str>,
    ) -> ApiResult<Page<GameServer>> {
        self.call("servers")?;
        let mut items = lock(&self.servers).clone();
        items.sort_by_key(|server| server.playing);
        if order == ServerOrder::MostPlayersFirst {
            items.reverse();
        }
        let mut more = lock(&self.more_pages);
        let next = (*more > 0).then(|| "more".to_owned());
        *more = more.saturating_sub(1);
        Ok(Page { items, next })
    }
    async fn private_servers(
        &self,
        who: &Credential,
        _place: PlaceId,
        _cursor: Option<&str>,
    ) -> ApiResult<Page<PrivateServer>> {
        self.call_as("private_servers", &who.cookie)?;
        Ok(Page {
            items: lock(&self.private).clone(),
            next: None,
        })
    }
    async fn create_private_server(
        &self,
        who: &Credential,
        _universe: UniverseId,
        _name: &str,
    ) -> ApiResult<()> {
        self.call_as("create_private_server", &who.cookie)?;
        Ok(())
    }
    async fn renew_join_code(
        &self,
        who: &Credential,
        _server: u64,
    ) -> ApiResult<Option<SecretString>> {
        self.call_as("renew_join_code", &who.cookie)?;
        Ok(Some("FAKE-NEW-LINK".into()))
    }
    async fn experience_ban(&self, who: &Credential, _: PlaceId) -> ApiResult<Option<String>> {
        self.call_as("experience_ban", &who.cookie)?;
        if std::mem::take(&mut *lock(&self.ban_challenge)) {
            return Err(ApiError::ChallengeRequired { kind: None });
        }
        if let Some(wait) = lock(&self.ban_limit).take() {
            return Err(ApiError::RateLimited {
                retry_after: Some(wait),
            });
        }
        Ok(lock(&self.banned).clone())
    }
    async fn probe_server(
        &self,
        who: &Credential,
        _place: PlaceId,
        job: JobId,
    ) -> ApiResult<JoinProbe> {
        {
            let mut busy = lock(&self.probing);
            busy.0 += 1;
            busy.1 = busy.1.max(busy.0);
        }
        for _ in 0..8 {
            yield_once().await;
        }
        lock(&self.probing).0 -= 1;
        self.call_as("probe_server", &who.cookie)?;
        let known = lock(&self.servers).iter().any(|server| server.job == job);
        Ok(if known {
            let address = lock(&self.addresses).get(&job).copied();
            JoinProbe::Reachable { address }
        } else {
            JoinProbe::Gone
        })
    }
    async fn resolve_target(&self, who: &Credential, target: JoinTarget) -> ApiResult<JoinTarget> {
        self.call_as("resolve_target", &who.cookie)?;
        Ok(match target {
            JoinTarget::PrivateServer {
                place,
                link_code,
                access_code: None,
            } => JoinTarget::PrivateServer {
                place,
                link_code,
                access_code: Some(PrivateCode("FAKE-ACCESS".to_owned())),
            },
            other => other,
        })
    }
    async fn find_player(
        &self,
        _who: Option<&Credential>,
        _place: PlaceId,
        user: UserId,
    ) -> ApiResult<Option<GameServer>> {
        self.call("find_player")?;
        let token = user.to_string();
        Ok(lock(&self.servers)
            .iter()
            .find(|server| server.player_tokens.contains(&token))
            .cloned())
    }
}

#[async_trait]
impl AccountActionsApi for MockApi {
    async fn pin_state(&self, who: &Credential) -> ApiResult<PinState> {
        self.call_as("pin_state", &who.cookie)?;
        Ok(PinState {
            enabled: false,
            unlocked: true,
        })
    }
    async fn unlock_pin(&self, who: &Credential, _pin: &SecretString) -> ApiResult<()> {
        self.call_as("unlock_pin", &who.cookie).map(drop)
    }
    async fn change_password(
        &self,
        who: &Credential,
        _current: &SecretString,
        _new: &SecretString,
    ) -> ApiResult<Option<SecretString>> {
        self.call_as("change_password", &who.cookie)?;
        Ok(None)
    }
    async fn change_email(
        &self,
        who: &Credential,
        _password: &SecretString,
        _email: &str,
    ) -> ApiResult<()> {
        self.call_as("change_email", &who.cookie).map(drop)
    }
    async fn set_follow_privacy(&self, who: &Credential, _value: FollowPrivacy) -> ApiResult<()> {
        self.call_as("set_follow_privacy", &who.cookie).map(drop)
    }
    async fn set_display_name(
        &self,
        who: &Credential,
        _user: UserId,
        _display_name: &str,
    ) -> ApiResult<()> {
        self.call_as("set_display_name", &who.cookie).map(drop)
    }
    async fn send_friend_request(&self, who: &Credential, _to: UserId) -> ApiResult<()> {
        self.call_as("send_friend_request", &who.cookie).map(drop)
    }
    async fn set_blocked(&self, who: &Credential, _user: UserId, _blocked: bool) -> ApiResult<()> {
        self.call_as("set_blocked", &who.cookie).map(drop)
    }
    async fn blocked_users(&self, who: &Credential) -> ApiResult<Vec<User>> {
        self.call_as("blocked_users", &who.cookie)?;
        Ok(Vec::new())
    }
    async fn outfits(&self, _user: UserId) -> ApiResult<Vec<Outfit>> {
        self.call("outfits")?;
        Ok(Vec::new())
    }
    async fn wear_outfit(&self, who: &Credential, _outfit: u64) -> ApiResult<WearResult> {
        self.call_as("wear_outfit", &who.cookie)?;
        Ok(WearResult::default())
    }
}

/// Remembers rotated cookies.
#[derive(Default)]
pub struct MockCookieSink {
    pub rotated: Mutex<Vec<(AccountId, SecretString)>>,
}

impl CookieSink for MockCookieSink {
    fn cookie_rotated(&self, account: AccountId, _sent: &SecretString, cookie: SecretString) {
        lock(&self.rotated).push((account, cookie));
    }
}

/// Keeps every saved version. The last one is live.
#[derive(Default)]
pub struct MemoryVault {
    versions: Mutex<Vec<(VaultData, Option<String>)>>,
    exports: Mutex<HashMap<PathBuf, (String, Vec<AccountRecord>)>>,
}

impl MemoryVault {
    fn read(&self, back: usize, key: &VaultKey) -> Result<VaultData, VaultError> {
        let versions = lock(&self.versions);
        let Some((data, password)) = versions.iter().rev().nth(back) else {
            return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
        };
        match (password, key) {
            (None, _) => Ok(data.clone()),
            (Some(_), VaultKey::WindowsUser) => Err(VaultError::PasswordRequired),
            (Some(right), VaultKey::Password(given)) if right == given.expose() => Ok(data.clone()),
            (Some(_), VaultKey::Password(_)) => Err(VaultError::Decrypt),
        }
    }
}

impl Vault for MemoryVault {
    fn write_export(
        &self,
        file: &Path,
        records: &[AccountRecord],
        password: &SecretString,
    ) -> Result<(), VaultError> {
        let export = (password.expose().clone(), records.to_vec());
        lock(&self.exports).insert(file.to_owned(), export);
        Ok(())
    }
    fn read_export(
        &self,
        file: &Path,
        password: &SecretString,
    ) -> Result<Vec<AccountRecord>, VaultError> {
        match lock(&self.exports).get(file) {
            Some((right, records)) if right == password.expose() => Ok(records.clone()),
            Some(_) => Err(VaultError::Decrypt),
            None => Err(std::io::Error::from(std::io::ErrorKind::NotFound).into()),
        }
    }
    fn exists(&self) -> bool {
        !lock(&self.versions).is_empty()
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        Ok(lock(&self.versions)
            .last()
            .is_some_and(|(_, password)| password.is_some()))
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.read(0, key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        lock(&self.versions).push((data.clone(), password_of(key)));
        Ok(())
    }
    fn save_progress(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        let mut versions = lock(&self.versions);
        versions.pop();
        versions.push((data.clone(), password_of(key)));
        Ok(())
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        let older = lock(&self.versions).len().saturating_sub(1);
        Ok((1..=older)
            .map(|back| Backup {
                name: back.to_string(),
                taken_at: OffsetDateTime::UNIX_EPOCH,
                bytes: 0,
            })
            .collect())
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        let back = name
            .parse()
            .map_err(|_| VaultError::Corrupt("unknown backup"))?;
        self.read(back, key)
    }
    fn reseal_backups(&self, old: &VaultKey, new: &VaultKey) -> Result<Vec<String>, VaultError> {
        let (old, new) = (password_of(old), password_of(new));
        let mut kept = Vec::new();
        let mut versions = lock(&self.versions);
        for (back, (_, password)) in versions.iter_mut().rev().enumerate().skip(1) {
            if password.is_none() || *password == old || *password == new {
                password.clone_from(&new);
            } else {
                kept.push(back.to_string());
            }
        }
        Ok(kept)
    }
}

fn password_of(key: &VaultKey) -> Option<String> {
    match key {
        VaultKey::WindowsUser => None,
        VaultKey::Password(password) => Some(password.expose().clone()),
    }
}

/// Records launches and hands out process keys.
#[derive(Default)]
pub struct MockLauncher {
    pub launched: Mutex<Vec<(AccountId, JoinTarget)>>,
    pub failures: Mutex<VecDeque<LaunchError>>,
}

#[async_trait]
impl ClientLauncher for MockLauncher {
    async fn launch(&self, request: LaunchRequest) -> Result<Option<ProcessKey>, LaunchError> {
        if let Some(error) = lock(&self.failures).pop_front() {
            return Err(error);
        }
        let mut launched = lock(&self.launched);
        launched.push((request.account, request.target));
        let pid = u32::try_from(launched.len()).unwrap_or(u32::MAX);
        Ok(Some(ProcessKey { pid, started: 1 }))
    }
}

/// Set `held_by_roblox` to simulate a running client.
#[derive(Default)]
pub struct MockGuard {
    pub held_by_roblox: Mutex<bool>,
    held: Mutex<Option<SingletonMode>>,
}

impl SingletonGuard for MockGuard {
    fn hold(&self, mode: SingletonMode) -> Result<(), LaunchError> {
        if *lock(&self.held_by_roblox) {
            return Err(LaunchError::SingletonHeld);
        }
        *lock(&self.held) = Some(mode);
        Ok(())
    }
    fn release(&self) {
        *lock(&self.held) = None;
    }
    fn is_held(&self) -> bool {
        lock(&self.held).is_some()
    }
}

/// A fake process table.
#[derive(Default)]
pub struct MockProcesses {
    pub running: Mutex<Vec<ProcessSample>>,
    pub windows: Mutex<HashMap<ProcessKey, WindowRect>>,
    pub closed: Mutex<Vec<ProcessKey>>,
    /// Every close by [`Self::kill`]: a stop the user asked for.
    pub killed: Mutex<Vec<ProcessKey>>,
    pub minimised: Mutex<Vec<ProcessKey>>,
    /// Every `suspend` (true) and `resume` (false), in order.
    pub frozen: Mutex<Vec<(ProcessKey, bool)>>,
    /// Makes `resume` fail, as Windows can.
    pub resume_fails: Mutex<bool>,
    /// Programs that `runs` finds.
    pub programs: Mutex<Vec<std::path::PathBuf>>,
    /// Makes `start` fail.
    pub start_fails: Mutex<bool>,
    pub memory_load: Mutex<u8>,
}

impl MockProcesses {
    fn require(&self, process: ProcessKey) -> Result<(), WatchError> {
        if lock(&self.running).iter().any(|p| p.key == process) {
            Ok(())
        } else {
            Err(WatchError::Gone)
        }
    }
}

impl ProcessControl for MockProcesses {
    fn roblox_open(&self) -> Result<RobloxOpen, WatchError> {
        let running = lock(&self.running);
        Ok(if running.is_empty() {
            RobloxOpen::Nothing
        } else if running
            .iter()
            .all(|p| p.is_tray && p.window_title.is_none())
        {
            RobloxOpen::Tray
        } else {
            RobloxOpen::Client
        })
    }
    fn close_tray(&self) -> Result<(), WatchError> {
        if self.roblox_open()? != RobloxOpen::Client {
            lock(&self.running).clear();
        }
        Ok(())
    }
    fn list(&self) -> Result<Vec<ProcessSample>, WatchError> {
        Ok(lock(&self.running).clone())
    }
    fn close(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.require(process)?;
        lock(&self.running).retain(|p| p.key != process);
        lock(&self.closed).push(process);
        Ok(())
    }
    fn kill(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.close(process)?;
        lock(&self.killed).push(process);
        Ok(())
    }
    fn suspend(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.require(process)?;
        lock(&self.frozen).push((process, true));
        Ok(())
    }
    fn resume(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.require(process)?;
        if *lock(&self.resume_fails) {
            return Err(WatchError::AccessDenied);
        }
        lock(&self.frozen).push((process, false));
        Ok(())
    }
    fn runs(&self, program: &std::path::Path) -> Result<bool, WatchError> {
        Ok(lock(&self.programs).iter().any(|p| p == program))
    }
    fn start(&self, program: &std::path::Path) -> Result<(), WatchError> {
        if *lock(&self.start_fails) {
            return Err(WatchError::AccessDenied);
        }
        lock(&self.programs).push(program.to_owned());
        Ok(())
    }
    fn set_priority(&self, process: ProcessKey, _: ProcessPriority) -> Result<(), WatchError> {
        self.require(process)
    }
    fn window_rect(&self, process: ProcessKey) -> Result<WindowRect, WatchError> {
        self.require(process)?;
        lock(&self.windows)
            .get(&process)
            .copied()
            .ok_or(WatchError::NoWindow)
    }
    fn move_window(&self, process: ProcessKey, rect: WindowRect) -> Result<(), WatchError> {
        self.require(process)?;
        lock(&self.windows).insert(process, rect);
        Ok(())
    }
    fn focus(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.require(process)
    }
    fn minimise(&self, process: ProcessKey) -> Result<(), WatchError> {
        self.require(process)?;
        lock(&self.minimised).push(process);
        Ok(())
    }
    fn memory_load(&self) -> Result<u8, WatchError> {
        Ok(*lock(&self.memory_load))
    }
    fn monitors(&self) -> Result<Vec<WindowRect>, WatchError> {
        Ok(vec![WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        }])
    }
}

/// A scanner that reads nothing and answers what a test puts in.
#[derive(Default)]
pub struct MockScanner {
    /// What a scan of this process finds.
    pub found: Mutex<HashMap<ProcessKey, Marker>>,
    /// The next scans are refused.
    pub denied: Mutex<bool>,
    /// Every process scanned, and where from.
    pub scanned: Mutex<Vec<(ProcessKey, u64)>>,
}

impl MemoryScanner for MockScanner {
    fn scan(
        &self,
        process: ProcessKey,
        _: &[String],
        from: u64,
        _: &AtomicBool,
    ) -> Result<ScanResult, WatchError> {
        lock(&self.scanned).push((process, from));
        if *lock(&self.denied) {
            return Err(WatchError::AccessDenied);
        }
        Ok(ScanResult {
            found: lock(&self.found).get(&process).copied(),
            next: from + 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountRecord;
    use crate::traits::RobloxApi;

    fn credential(cookie: &str) -> Credential {
        Credential {
            account: AccountId::random(),
            cookie: cookie.into(),
        }
    }

    #[tokio::test]
    async fn api_is_object_safe_and_scripts_failures() {
        let mock = MockApi::default().with_user("FAKE-COOKIE-1", 1, "fake_one");
        mock.fail_next(ApiError::CodeInvalidOrExpired);
        let api: &dyn RobloxApi = &mock;
        let who = credential("FAKE-COOKIE-1");
        let code = || QuickLoginCode::parse("FAKE12").unwrap();
        assert_eq!(
            api.look_up(&who, code()).await.unwrap_err(),
            ApiError::CodeInvalidOrExpired
        );
        let pending = api.look_up(&who, code()).await.unwrap();
        api.approve(&who, pending).await.unwrap();
        assert_eq!(mock.calls(), ["look_up", "look_up", "approve"]);
    }

    #[tokio::test]
    async fn rotation_kills_the_old_cookie() {
        let api = MockApi::default().with_user("FAKE-COOKIE-1", 1, "fake_one");
        let who = credential("FAKE-COOKIE-1");
        let fresh = api.sign_out_others(&who).await.unwrap();
        assert_eq!(
            api.validate(&who.cookie).await.unwrap_err(),
            ApiError::SessionExpired
        );
        assert_eq!(api.validate(&fresh).await.unwrap().user.id, UserId(1));
    }

    #[test]
    fn vault_keeps_versions_and_passwords() {
        let vault = MemoryVault::default();
        let key = VaultKey::Password("FAKE-PASS".into());
        let mut data = VaultData::default();
        data.accounts.push(AccountRecord {
            account: Default::default(),
            cookie: None,
            password: None,
        });
        vault.save(&data, &key).unwrap();
        vault.save(&VaultData::default(), &key).unwrap();
        assert!(vault.open(&key).unwrap().accounts.is_empty());
        let backup = &vault.backups().unwrap()[0];
        let restored = vault.open_backup(&backup.name, &key).unwrap();
        assert_eq!(restored.accounts.len(), 1);
        assert!(matches!(
            vault.open(&VaultKey::Password("nope".into())),
            Err(VaultError::Decrypt)
        ));
    }
}
