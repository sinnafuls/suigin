//! Orchestration shared by the GUI, CLI and local API.
//!
//! Front ends talk only to [`Engine`]. Its methods return errors to the caller
//! and announce changes as [`Event`]s.

mod actions;
mod challenges;
#[cfg(test)]
mod client_tests;
mod clients;
mod error;
mod export;
mod groups;
mod health;
mod history;
mod moderation;
mod notify;
mod notify_more;
mod place_files;
mod power;
mod proxies;
mod refresh;
mod remote;
mod reports;
#[cfg(test)]
mod state_tests;
mod status_post;
mod store;
#[cfg(test)]
mod system_tests;
#[cfg(test)]
mod tests;
mod watch;
mod webshare_relay;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock, Weak};

use ram_core::clock::{Clock, SystemClock};
use ram_core::quick_login::{DeviceInfo, LoginOffer, OfferStatus, PendingApproval, QuickLoginCode};
use ram_core::roblox::{NewLogin, User};
use ram_core::settings::{FavouriteGame, RecentGame, RemoteScope, Settings};
use ram_core::traits::{Backup, ImportPreview, LegacyImporter, RobloxApi, VaultData, VaultKey};
use ram_core::{
    Account, AccountId, AccountRecord, AccountState, ApiError, Event, Explain, Proof, RedactedBody,
    SecretString, SessionHealth, Severity, StateKind, StatusCounts, UserId,
};
#[cfg(test)]
use time::Duration;
use time::{OffsetDateTime, UtcOffset};
use tokio::sync::{broadcast, watch as signal};
use tokio::task::AbortHandle;
use uuid::Uuid;

pub use challenges::CaptchaSecret;
pub use clients::ClientParts;
use clients::Clients;
pub use clients::helper::Helper;
pub use clients::server_pick::{Located, RegionLookup};
pub use clients::unlocker::Unlocker;
pub use error::EngineError;
pub use export::{ExportOptions, ExportPreview};
pub use moderation::Refused;
pub use notify::{Delivery, Notifier};
pub use place_files::PlacesImported;
pub use ram_watch::layout::Spread;
pub use remote::ScriptChange;
pub use store::Store;
use store::find_mut;
const EVENT_BUFFER: usize = 1024;

/// A code that was looked up as one account. Approving consumes it, and always
/// uses that same account.
#[derive(Debug)]
#[must_use = "show the device and let the user approve or decline"]
pub struct Approval {
    account: AccountId,
    pending: PendingApproval,
}

impl Approval {
    pub fn account(&self) -> AccountId {
        self.account
    }

    pub fn device(&self) -> &DeviceInfo {
        self.pending.device()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportSummary {
    pub added: usize,
    /// Already present, so left as they were.
    pub skipped: usize,
}

pub struct Engine {
    store: Arc<Store>,
    api: Arc<dyn RobloxApi>,
    importer: Arc<dyn LegacyImporter>,
    events: broadcast::Sender<Event>,
    clients: Option<Clients>,
    clock: Arc<dyn Clock>,
    /// Held while a cookie is being replaced, so that no launch or sign-in
    /// reads or writes it in between.
    signing: tokio::sync::Mutex<()>,
    /// Counts the times running session checks were told to stop.
    stop_checks: signal::Sender<u64>,
    /// The timed switch and the webhooks.
    scheduled: clients::schedules::State,
    /// Script hosts and what their files say.
    scripted: clients::scripts::State,
    /// Which proxy session checks use next.
    proxy_state: std::sync::Mutex<proxies::State>,
    history_state: history::State,
    power_state: power::State,
    /// The task that renews old sign-ins.
    refresher: OnceLock<AbortHandle>,
}

impl Engine {
    /// An engine that cannot start or watch clients. `store` must be the cookie
    /// sink that `api` was built with. Call inside a tokio runtime.
    pub fn new(
        store: Arc<Store>,
        api: Arc<dyn RobloxApi>,
        importer: Arc<dyn LegacyImporter>,
    ) -> Arc<Self> {
        Self::build(store, api, importer, None)
    }

    /// Like [`Self::new`], with clients on this PC.
    pub fn with_clients(
        store: Arc<Store>,
        api: Arc<dyn RobloxApi>,
        importer: Arc<dyn LegacyImporter>,
        parts: ClientParts,
    ) -> Arc<Self> {
        let engine = Self::build(store, api, importer, Some(parts));
        tokio::spawn(clients::watch_clients(Arc::downgrade(&engine)));
        // Only here: renewing needs to know which clients are running.
        engine.start_refreshing();
        engine
    }

    fn build(
        store: Arc<Store>,
        api: Arc<dyn RobloxApi>,
        importer: Arc<dyn LegacyImporter>,
        parts: Option<ClientParts>,
    ) -> Arc<Self> {
        let clock = Arc::new(SystemClock::default());
        Self::build_timed(store, api, importer, parts, clock)
    }

    fn build_timed(
        store: Arc<Store>,
        api: Arc<dyn RobloxApi>,
        importer: Arc<dyn LegacyImporter>,
        parts: Option<ClientParts>,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let engine = Arc::new(Self {
            store,
            api,
            importer,
            clients: parts.map(|parts| Clients::new(parts, events.clone())),
            events,
            clock,
            signing: tokio::sync::Mutex::default(),
            stop_checks: signal::Sender::new(0),
            scheduled: Default::default(),
            scripted: Default::default(),
            proxy_state: Default::default(),
            history_state: Default::default(),
            power_state: Default::default(),
            refresher: OnceLock::new(),
        });
        tokio::spawn(save_rotated_cookies(
            Arc::clone(&engine.store),
            Arc::downgrade(&engine),
        ));
        engine
    }

    fn start_refreshing(self: &Arc<Self>) {
        let task = tokio::spawn(refresh::keep_fresh(Arc::downgrade(self)));
        // Set once: this is called once.
        let _ = self.refresher.set(task.abort_handle());
    }

    /// The counts for the status line.
    pub fn status(&self) -> Result<StatusCounts, EngineError> {
        let accounts = self.accounts()?;
        let states = accounts.iter().map(|account| account.state.kind);
        let mut counts = StatusCounts::of(states, env!("CARGO_PKG_VERSION"));
        counts.clients = self.instances().ok().map(|all| all.len());
        counts.uptime_secs = counts.clients.map(|_| self.clock.steady().as_secs());
        Ok(counts)
    }

    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Direct access for reads that need no account.
    pub fn api(&self) -> &dyn RobloxApi {
        &*self.api
    }

    fn emit(&self, event: Event) {
        // An error only means that nobody is listening.
        let _ = self.events.send(event);
    }

    fn warn(&self, severity: Severity, error: &impl Explain) {
        let why = error.explain();
        self.emit(Event::Notice {
            severity,
            message: why.message,
            next_step: Some(why.next_step),
        });
    }

    async fn change<T>(&self, change: impl FnOnce(&mut VaultData) -> T) -> Result<T, EngineError> {
        let result = self.store.update(change).await;
        self.apply_settings();
        self.emit(Event::DataChanged);
        result
    }

    /// Any change to the data can bring new settings: an edit, an import or a
    /// restored backup.
    fn apply_settings(&self) {
        if let Some(clients) = &self.clients
            && let Ok(settings) = self.settings()
        {
            self.heed_memory_setting(&settings);
            // Turning it off releases at once; on waits for the next check.
            if !settings.power.on() {
                self.want_awake(false);
            }
            if let Err(error) = clients.apply(&settings.launch) {
                self.warn(Severity::Warning, &error);
            }
        }
    }

    // ---------------------------------------------------------------- vault

    /// `None` when there is no vault yet, otherwise whether it needs a password.
    pub async fn vault_needs_password(&self) -> Result<Option<bool>, EngineError> {
        let answer = self.store.blocking(|vault| {
            if vault.exists() {
                vault.needs_password().map(Some)
            } else {
                Ok(None)
            }
        });
        Ok(answer.await??)
    }

    /// Opens the vault, or creates it on first run.
    pub async fn unlock(&self, key: VaultKey) -> Result<(), EngineError> {
        self.store.unlock(key).await?;
        let now = self.clock.wall();
        self.store.stage_progress(|data| data.history.prune(now));
        self.apply_settings();
        self.emit(Event::DataChanged);
        Ok(())
    }

    /// Protects the file and its backups with `key`. Backups that cannot be
    /// moved to it are kept as they are and reported as a notice.
    pub async fn change_key(&self, key: VaultKey) -> Result<(), EngineError> {
        let message = match self.store.change_key(key).await? {
            Ok(kept) if kept.is_empty() => return Ok(()),
            Ok(kept) => format!(
                "These backups still have their old protection: {}.",
                kept.join(", ")
            ),
            Err(error) => format!(
                "The backups still have their old protection. {}",
                error.explain().message
            ),
        };
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message,
            next_step: Some("Keep the old password while you may need them.".to_owned()),
        });
        Ok(())
    }

    /// Retries unsaved changes. Waits for a cookie that is being replaced, so
    /// that it is part of what is saved.
    pub async fn flush(&self) -> Result<(), EngineError> {
        let _signing = self.signing.lock().await;
        self.store.save().await
    }

    /// Call before exit: ends the renewing of sign-ins, between two accounts,
    /// and saves. An exit in the middle of a renewal would lose the only cookie
    /// that still works.
    pub async fn close(&self) -> Result<(), EngineError> {
        let _signing = self.signing.lock().await;
        // It cannot be sending or saving while the lock is held here.
        if let Some(refresher) = self.refresher.get() {
            refresher.abort();
        }
        // The last chance for a client that could not be resumed. Those still
        // held for their time are resumed as the runtime stops.
        if let Some(clients) = &self.clients {
            clients.retry_thaw();
        }
        self.want_awake(false);
        self.store.save().await
    }

    pub async fn backups(&self) -> Result<Vec<Backup>, EngineError> {
        Ok(self.store.blocking(|vault| vault.backups()).await??)
    }

    /// Replaces the current data. The version it replaces becomes a backup.
    pub async fn restore_backup(&self, name: String, key: VaultKey) -> Result<(), EngineError> {
        let data = self
            .store
            .blocking(move |vault| vault.open_backup(&name, &key))
            .await??;
        self.change(|current| {
            let written_to = current.settings.scripts.written_to();
            // A record of what happened is not rolled back.
            let history = std::mem::take(&mut current.history);
            *current = data;
            current.history = history;
            make_quiet(current);
            current.settings.scripts.retire(written_to);
        })
        .await
    }

    /// Gets out of a damaged or missing account file: moves it aside, makes the
    /// backup the account file and unlocks it.
    pub async fn recover(&self, name: String, key: VaultKey) -> Result<(), EngineError> {
        let recovered = self.store.recover(name.clone(), key.clone(), make_quiet);
        if !recovered.await? {
            return self.restore_backup(name, key).await;
        }
        // The file is open by now, so a failed write is said, not returned; the
        // next save retries it.
        if let Err(error) = self.store.save().await {
            self.warn(Severity::Error, &error);
        }
        self.apply_settings();
        self.emit(Event::DataChanged);
        Ok(())
    }

    /// Puts an unreadable account file and its backups aside, deleting nothing,
    /// so that a new file can be made. Only while locked.
    pub async fn set_aside(&self) -> Result<(), EngineError> {
        self.store.set_aside().await
    }

    // --------------------------------------------------------------- import

    /// Reads the original app's files. Saves nothing.
    pub async fn preview_import(
        &self,
        file: PathBuf,
        password: Option<SecretString>,
    ) -> Result<ImportPreview, EngineError> {
        let importer = Arc::clone(&self.importer);
        let preview =
            tokio::task::spawn_blocking(move || importer.preview(&file, password.as_ref()));
        Ok(preview.await.map_err(|_| EngineError::TaskFailed)??)
    }

    /// Adds what is new. Existing accounts and games are never changed.
    /// Settings are taken only when `with_settings` is set.
    pub async fn commit_import(
        &self,
        preview: ImportPreview,
        with_settings: bool,
    ) -> Result<ImportSummary, EngineError> {
        self.change(|data| {
            let mut summary = ImportSummary {
                added: 0,
                skipped: 0,
            };
            for record in preview.data.accounts {
                if data.accounts.iter().any(|have| same_user(have, &record)) {
                    summary.skipped += 1;
                } else {
                    data.accounts.push(record);
                    summary.added += 1;
                }
            }
            for game in preview.data.favourites {
                if !data.favourites.contains(&game) {
                    data.favourites.push(game);
                }
            }
            for game in preview.data.recent {
                if !data.recent.iter().any(|have| have.place == game.place) {
                    data.recent.push(game);
                }
            }
            if with_settings {
                let written_to = data.settings.scripts.written_to();
                data.settings = preview.data.settings;
                data.settings.leave_risky_off();
                data.settings.scripts.retire(written_to);
            }
            // A schedule never starts by itself on accounts that just arrived,
            // and none of them is removed by itself.
            data.schedules.switch_off();
            data.grouping.switch_off();
            data.settings.general.remove_finished = false;
            summary
        })
        .await
    }

    // ------------------------------------------------------------- accounts

    /// In display order, without secrets.
    pub fn accounts(&self) -> Result<Vec<Account>, EngineError> {
        self.store
            .read(|data| data.accounts.iter().map(|r| r.account.clone()).collect())
    }

    pub async fn edit_account(
        &self,
        id: AccountId,
        edit: impl FnOnce(&mut Account),
    ) -> Result<(), EngineError> {
        self.change(|data| groups::edit(data, id, edit)).await?
    }

    /// Edits several accounts with one save. Missing ones are skipped.
    pub async fn edit_accounts(
        &self,
        ids: &[AccountId],
        mut edit: impl FnMut(&mut Account),
    ) -> Result<(), EngineError> {
        self.change(|data| {
            for &id in ids {
                match groups::edit(data, id, &mut edit) {
                    Ok(()) | Err(EngineError::NoSuchAccount) => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })
        .await?
    }

    pub async fn remove_accounts(&self, ids: &[AccountId]) -> Result<(), EngineError> {
        self.change(|data| {
            data.accounts.retain(|r| !ids.contains(&r.account.id));
            data.schedules.forget(ids);
            data.grouping.forget(ids);
            for script in &mut data.settings.scripts.library {
                script.accounts.retain(|id| !ids.contains(id));
            }
        })
        .await?;
        // Their files go with them, and no longer wait for the next visit.
        self.sync_scripts().await
    }

    /// Accounts missing from `order` keep their relative order at the end.
    pub async fn reorder_accounts(&self, order: &[AccountId]) -> Result<(), EngineError> {
        self.arrange_accounts(order, Vec::new()).await
    }

    /// Reorders and moves accounts to other groups with one save.
    pub async fn arrange_accounts(
        &self,
        order: &[AccountId],
        groups: Vec<(AccountId, String)>,
    ) -> Result<(), EngineError> {
        self.change(|data| {
            for (id, group) in groups {
                match groups::edit(data, id, |account| account.list_under(group)) {
                    Ok(()) | Err(EngineError::NoSuchAccount) => {}
                    Err(error) => return Err(error),
                }
            }
            data.accounts.sort_by_key(|record| {
                order
                    .iter()
                    .position(|id| *id == record.account.id)
                    .unwrap_or(usize::MAX)
            });
            Ok(())
        })
        .await?
    }

    /// Checks the cookie with Roblox, then adds the account, or renews the
    /// cookie of the one with the same user.
    pub async fn add_by_cookie(&self, cookie: SecretString) -> Result<AccountId, EngineError> {
        self.add_pasted(cookie, None).await
    }

    /// [`Self::add_by_cookie`] with the password that came with the cookie. It
    /// is kept only if saving passwords is on.
    pub async fn add_pasted(
        &self,
        cookie: SecretString,
        password: Option<SecretString>,
    ) -> Result<AccountId, EngineError> {
        let _signing = self.signing.lock().await;
        let login = self.api.validate(&cookie).await?;
        self.save_login(login, password).await
    }

    /// Who a cookie belongs to, without saving anything.
    pub async fn identify(&self, cookie: SecretString) -> Result<NewLogin, EngineError> {
        let _signing = self.signing.lock().await;
        Ok(self.api.validate(&cookie).await?)
    }

    /// [`Self::add_pasted`] for a sign-in that [`Self::identify`] answered for.
    pub async fn add_identified(
        &self,
        login: NewLogin,
        password: Option<SecretString>,
    ) -> Result<AccountId, EngineError> {
        let _signing = self.signing.lock().await;
        self.save_login(login, password).await
    }

    /// Renews the cookie of one account. Refuses a different user's cookie.
    pub async fn sign_in_again(
        &self,
        id: AccountId,
        cookie: SecretString,
    ) -> Result<(), EngineError> {
        self.sign_in_pasted(id, cookie, None).await
    }

    /// [`Self::sign_in_again`] with the password that came with the cookie. It
    /// is kept only if saving passwords is on.
    pub async fn sign_in_pasted(
        &self,
        id: AccountId,
        cookie: SecretString,
        password: Option<SecretString>,
    ) -> Result<(), EngineError> {
        let _signing = self.signing.lock().await;
        let login = self.api.validate(&cookie).await?;
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        let state = self
            .change(|data| {
                let keep = data.settings.general.save_passwords;
                let record = find_mut(data, id).ok_or(EngineError::NoSuchAccount)?;
                if !belongs_to(&record.account, &login.user) {
                    return Err(EngineError::WrongUser);
                }
                let cleared = renew(record, login, password.filter(|_| keep), now);
                Ok(cleared)
            })
            .await??;
        self.signed_in(id, state);
        Ok(())
    }

    fn signed_in(&self, account: AccountId, cleared: Option<AccountState>) {
        self.emit(Event::Health {
            account,
            health: SessionHealth::Healthy,
        });
        if let Some(state) = cleared {
            self.emit(Event::AccountState { account, state });
        }
    }

    async fn save_login(
        &self,
        login: NewLogin,
        password: Option<SecretString>,
    ) -> Result<AccountId, EngineError> {
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        let (id, cleared) = self
            .change(|data| {
                let password = password.filter(|_| data.settings.general.save_passwords);
                let existing = data
                    .accounts
                    .iter_mut()
                    .find(|r| belongs_to(&r.account, &login.user));
                if let Some(record) = existing {
                    let cleared = renew(record, login, password, now);
                    return (record.account.id, cleared);
                }
                let mut record = AccountRecord {
                    account: Account::default(),
                    cookie: None,
                    password: None,
                };
                renew(&mut record, login, password, now);
                let id = record.account.id;
                data.accounts.push(record);
                (id, None)
            })
            .await?;
        self.signed_in(id, cleared);
        Ok(id)
    }

    /// Signs out every other session and keeps the replacement cookie.
    pub async fn sign_out_others(&self, id: AccountId) -> Result<(), EngineError> {
        let _signing = self.signing.lock().await;
        let who = self.store.credential(id)?;
        let answer = self.api.sign_out_others(&who).await;
        let cookie = self.seen(&who, answer).await?;
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        let kept = cookie.clone();
        self.change(|data| {
            let record = find_mut(data, id).ok_or(EngineError::NoSuchAccount)?;
            record.cookie = Some(kept);
            record.account.last_refresh_attempt = Some(now);
            Ok::<_, EngineError>(())
        })
        .await??;
        let proof = health::Verdict::Proof(Proof::Check);
        self.judge_and_save(id, Some(&cookie), proof).await;
        Ok(())
    }

    /// Asks what every account is doing. Roblox answers only a signed-in
    /// account, so the first that works asks for all of them.
    pub async fn refresh_presence(&self) -> Result<(), EngineError> {
        /// Accounts tried in one round, so many dead ones cause no burst.
        const TRIES: usize = 3;
        let (users, askers) = self.store.read(|data| {
            let ids = data.accounts.iter().map(|r| r.account.user_id);
            let users: Vec<UserId> = ids.filter(|id| id.0 != 0).collect();
            let able = data.accounts.iter().filter(|r| {
                let state = &r.account.state;
                r.cookie.is_some()
                    && !state.blocks_launch()
                    && state.kind != StateKind::NeedsSecurityCheck
            });
            let askers: Vec<AccountId> = able.map(|r| r.account.id).take(TRIES).collect();
            (users, askers)
        })?;
        if users.is_empty() {
            return Ok(());
        }
        let mut refused = false;
        for id in askers {
            let who = self.store.credential(id)?;
            match self.api.presence(Some(&who), &users).await {
                Ok(presences) => {
                    self.emit(Event::Presence { presences });
                    return Ok(());
                }
                // Not proof that the account is signed out: the session check
                // decides that.
                Err(ApiError::SessionExpired) => refused = true,
                Err(error) => return Err(error.into()),
            }
        }
        if refused {
            return Err(ApiError::Unexpected {
                status: 401,
                body: RedactedBody::new("", &[]),
            }
            .into());
        }
        Ok(())
    }

    // --------------------------------------------------------- Quick Log In

    /// Asks Roblox which device a code belongs to. Approves nothing.
    pub async fn look_up_code(
        &self,
        id: AccountId,
        code: QuickLoginCode,
    ) -> Result<Approval, EngineError> {
        let who = self.store.credential(id)?;
        let answer = self.api.look_up(&who, code).await;
        let pending = self.seen(&who, answer).await?;
        Ok(Approval {
            account: id,
            pending,
        })
    }

    /// Call only because the user just pressed Approve. To decline, drop the
    /// [`Approval`]; the code then expires by itself.
    pub async fn approve_code(&self, approval: Approval) -> Result<(), EngineError> {
        let who = self.store.credential(approval.account)?;
        let answer = self.api.approve(&who, approval.pending).await;
        self.seen(&who, answer).await
    }

    pub async fn create_offer(&self) -> Result<LoginOffer, EngineError> {
        Ok(self.api.create_offer().await?)
    }

    /// Poll every 3 to 5 seconds.
    pub async fn poll_offer(&self, offer: &LoginOffer) -> Result<OfferStatus, EngineError> {
        if offer.expires_at <= self.clock.wall() {
            return Ok(OfferStatus::Expired);
        }
        Ok(self.api.poll_offer(offer).await?)
    }

    pub async fn cancel_offer(&self, offer: LoginOffer) -> Result<(), EngineError> {
        Ok(self.api.cancel_offer(offer).await?)
    }

    /// After [`OfferStatus::Validated`]: signs in and saves the account.
    pub async fn finish_offer(&self, offer: LoginOffer) -> Result<AccountId, EngineError> {
        let _signing = self.signing.lock().await;
        let login = self.api.redeem_offer(offer).await?;
        self.save_login(login, None).await
    }

    // ------------------------------------------------------ everything else

    pub fn settings(&self) -> Result<Settings, EngineError> {
        self.store.read(|data| data.settings.clone())
    }

    pub async fn set_settings(&self, settings: Settings) -> Result<(), EngineError> {
        let before = self.settings()?.remote;
        let scripts_before = self.settings()?.scripts;
        // What a server wrote goes with its permission, or with the server.
        let taken_back = before.allows(RemoteScope::Scripts)
            && (!settings.remote.allows(RemoteScope::Scripts)
                || settings.remote.endpoint != before.endpoint);
        let saved = self
            .change(|data| {
                // Script hosts are approved and removed by their own calls only,
                // so that a save made meanwhile cannot undo or add one.
                let hosts = std::mem::take(&mut data.settings.scripts.hosts);
                let retired = std::mem::take(&mut data.settings.scripts.retired);
                let library = std::mem::take(&mut data.settings.scripts.library);
                data.settings = settings;
                data.settings.scripts.hosts = hosts;
                data.settings.scripts.retired = retired;
                // Scripts are saved and deleted by their own calls only.
                data.settings.scripts.library = library;
            })
            .await;
        if taken_back {
            self.clear_remote_scripts().await;
        }
        saved?;
        let after = self.settings()?.scripts;
        let turned = scripts_before.per_account_on() != after.per_account_on();
        if turned && self.has_host_env() {
            self.sync_scripts().await?;
        }
        Ok(())
    }

    /// The bearer token of the local API. `None` until one is made.
    pub fn api_token(&self) -> Result<Option<SecretString>, EngineError> {
        self.store.read(|data| data.secrets.api_token.clone())
    }

    /// Makes a new token. The old one stops working.
    pub async fn renew_api_token(&self) -> Result<SecretString, EngineError> {
        // Two v4 UUIDs hold 244 bits from the system's random source.
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let token = SecretString::new(token);
        let kept = token.clone();
        self.change(|data| data.secrets.api_token = Some(kept))
            .await?;
        Ok(token)
    }

    pub fn has_discord_webhook(&self) -> Result<bool, EngineError> {
        self.store
            .read(|data| data.secrets.discord_webhook.is_some())
    }

    pub async fn set_discord_webhook(&self, url: Option<SecretString>) -> Result<(), EngineError> {
        const WEBHOOKS: &str = "https://discord.com/api/webhooks/";
        if url
            .as_ref()
            .is_some_and(|u| !u.expose().starts_with(WEBHOOKS))
        {
            let why = "A Discord webhook starts with https://discord.com/api/webhooks/.";
            return Err(ApiError::InvalidInput(why).into());
        }
        self.change(|data| data.secrets.discord_webhook = url).await
    }

    /// Newest first.
    pub fn recent(&self) -> Result<Vec<RecentGame>, EngineError> {
        self.store.read(|data| data.recent.clone())
    }

    pub fn favourites(&self) -> Result<Vec<FavouriteGame>, EngineError> {
        self.store.read(|data| data.favourites.clone())
    }

    pub async fn set_favourites(&self, games: Vec<FavouriteGame>) -> Result<(), EngineError> {
        self.change(|data| data.favourites = games).await
    }
}

/// Nothing in an older file starts, or needs its notice accepted, by itself.
fn make_quiet(data: &mut VaultData) {
    data.schedules.switch_off();
    data.grouping.switch_off();
    data.settings.leave_risky_off();
}

/// Runs until the engine is dropped.
async fn save_rotated_cookies(store: Arc<Store>, engine: Weak<Engine>) {
    loop {
        store.rotated.notified().await;
        let result = store.save().await;
        let Some(engine) = engine.upgrade() else {
            return;
        };
        if let Err(error) = result {
            let why = error.explain();
            engine.emit(Event::Notice {
                severity: Severity::Error,
                message: format!("A renewed sign-in could not be saved. {}", why.message),
                next_step: Some(why.next_step),
            });
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // It holds the engine while it sends or saves, so it is only waiting.
        if let Some(refresher) = self.refresher.get() {
            refresher.abort();
        }
        // Wakes the saver so that it can see the engine is gone.
        self.store.rotated.notify_one();
    }
}

fn same_user(a: &AccountRecord, b: &AccountRecord) -> bool {
    let (a, b) = (&a.account, &b.account);
    if a.user_id.0 != 0 && b.user_id.0 != 0 {
        a.user_id == b.user_id
    } else {
        !a.username.is_empty() && a.username.eq_ignore_ascii_case(&b.username)
    }
}

/// An account imported without a user ID is matched by name.
fn belongs_to(account: &Account, user: &User) -> bool {
    if account.user_id.0 != 0 {
        account.user_id == user.id
    } else {
        account.username.eq_ignore_ascii_case(&user.name)
    }
}

fn set_user(account: &mut Account, user: User) {
    account.user_id = user.id;
    account.username = user.name;
    account.display_name = Some(user.display_name);
}

/// Puts a new sign-in into a record. Returns the state it cleared, if any.
fn renew(
    record: &mut AccountRecord,
    login: NewLogin,
    password: Option<SecretString>,
    now: OffsetDateTime,
) -> Option<AccountState> {
    set_user(&mut record.account, login.user);
    record.cookie = Some(login.cookie);
    if password.is_some() {
        record.password = password;
    }
    record.account.last_refresh_attempt = Some(now);
    record.account.moderation = None;
    let cleared = record.account.state.proved(Proof::SignIn)?;
    record.account.state = cleared.clone();
    Some(cleared)
}
