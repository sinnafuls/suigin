//! Which proxies a session check goes through. Only session checks do: every
//! other request goes the ordinary way.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ram_core::error::NetworkFailure;
use ram_core::proxy::{
    WEBSHARE_GATEWAY_HOST, WEBSHARE_GATEWAY_PORT, parse_list, webshare_country,
    webshare_gateway_user, webshare_lease_username,
};
use ram_core::roblox::NewLogin;
use ram_core::settings::{ProxyMode, ProxySettings, ProxySource};
use ram_core::traits::WebShareConfig;
use ram_core::{AccountId, ApiError, Event, SecretString, Severity};
use uuid::Uuid;

use crate::webshare_relay::{Lease, Relay};
use crate::{Engine, EngineError};

/// Proxies tried for one check.
pub(crate) const MOST_TRIES: usize = 3;

/// The WebShare settings last read, for the key they were read with.
struct Cached {
    key: SecretString,
    config: WebShareConfig,
}

/// A WebShare exit address for one account, kept while the app runs.
struct Rented {
    relay: Arc<Relay>,
    country: String,
}

/// What is kept while the app runs.
#[derive(Default)]
pub(crate) struct State {
    next: usize,
    /// The proxy of each account, in sticky mode.
    stuck: HashMap<AccountId, SecretString>,
    /// Proxies that could not be reached, each said once.
    dead: Vec<SecretString>,
    /// The WebShare config last read.
    webshare: Option<Cached>,
    /// One WebShare exit per account while the app runs.
    rentals: HashMap<AccountId, Rented>,
    /// Session numbers already handed out: none is ever used again.
    used_sessions: HashSet<u64>,
    next_session: u64,
    /// A WebShare failure was reported.
    webshare_said: bool,
}

impl State {
    fn is_dead(&self, proxy: &SecretString) -> bool {
        self.dead.iter().any(|dead| dead.expose() == proxy.expose())
    }

    /// The places in a list of `len` to try, in order: the live ones first.
    fn order(&mut self, list: &[SecretString], mode: ProxyMode, account: AccountId) -> Vec<usize> {
        let len = list.len();
        let start = match mode {
            ProxyMode::RoundRobin => {
                self.next = self.next.wrapping_add(1);
                self.next - 1
            }
            // A v4 UUID is 122 bits from the system's random source.
            ProxyMode::Random => (Uuid::new_v4().as_u128() % len as u128) as usize,
            ProxyMode::Sticky => {
                let kept = self.stuck.get(&account);
                let at =
                    kept.and_then(|kept| list.iter().position(|p| p.expose() == kept.expose()));
                at.unwrap_or_else(|| {
                    self.next = self.next.wrapping_add(1);
                    self.next - 1
                })
            }
        };
        let mut order: Vec<usize> = (0..len).map(|step| (start % len + step) % len).collect();
        order.sort_by_key(|at| self.is_dead(&list[*at]));
        order.truncate(MOST_TRIES);
        order
    }

    /// A session number nobody in this run has had.
    fn take_session(&mut self) -> u64 {
        loop {
            self.next_session = self.next_session.wrapping_add(1);
            let candidate = self.next_session;
            if candidate != 0 && self.used_sessions.insert(candidate) {
                return candidate;
            }
        }
    }
}

/// A proxy without its user and password.
fn shown(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    rest.rsplit_once('@').map_or(rest, |(_, server)| server)
}

/// What went wrong with WebShare, in words that never quote the key.
fn webshare_why(error: &ApiError) -> &'static str {
    match error {
        ApiError::InvalidInput(why) => why,
        ApiError::Network(_) => "The WebShare service could not be reached.",
        ApiError::RateLimited { .. } => "WebShare is limiting requests.",
        ApiError::Unexpected { status, .. } => match status {
            401 | 403 => "WebShare did not accept that API key.",
            _ => "WebShare answered with an error.",
        },
        ApiError::Malformed { .. } => "WebShare sent a reply this version does not understand.",
        _ => "WebShare could not be used.",
    }
}

impl Engine {
    /// How many proxies are saved.
    pub fn proxy_count(&self) -> Result<usize, EngineError> {
        self.store.read(|data| {
            let list = data.secrets.proxies.as_ref();
            list.map_or(0, |l| l.expose().lines().count())
        })
    }

    /// Saves the list, or removes it. It is never handed out again.
    pub async fn set_proxies(&self, list: Option<SecretString>) -> Result<(), EngineError> {
        let list = match list {
            Some(list) => {
                let parsed = parse_list(list.expose()).map_err(|_| {
                    ApiError::InvalidInput(
                        "Each line must be host:port, or an http, https or socks5 address \
                         with a port. At most 50 lines.",
                    )
                })?;
                let lines: Vec<&str> = parsed.iter().map(|p| p.expose().as_str()).collect();
                (!lines.is_empty()).then(|| SecretString::new(lines.join("\n")))
            }
            None => None,
        };
        *self.proxying() = State::default();
        self.change(|data| data.secrets.proxies = list).await
    }

    /// Whether a WebShare API key is saved.
    pub fn has_webshare_key(&self) -> Result<bool, EngineError> {
        self.store
            .read(|data| data.secrets.webshare_api_key.is_some())
    }

    /// Saves the WebShare API key, or removes it. It is never handed out again.
    pub async fn set_webshare_key(&self, key: Option<SecretString>) -> Result<(), EngineError> {
        if let Some(key) = &key {
            let text = key.expose();
            let usable =
                (1..=256).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic());
            if !usable {
                return Err(ApiError::InvalidInput(
                    "A WebShare API key has no spaces and at most 256 characters.",
                )
                .into());
            }
        }
        *self.proxying() = State::default();
        self.change(|data| data.secrets.webshare_api_key = key)
            .await
    }

    fn proxying(&self) -> std::sync::MutexGuard<'_, State> {
        let state = self.proxy_state.lock();
        state.unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Says once that WebShare could not be used. Never quotes a key.
    fn say_webshare_failed(&self, why: &str) {
        let first = {
            let mut state = self.proxying();
            !std::mem::replace(&mut state.webshare_said, true)
        };
        if first {
            tracing::warn!("WebShare could not be used for a session check");
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: format!("WebShare could not be used for session checks. {why}"),
                next_step: Some(
                    "Check the API key and plan in Settings, Proxies, or turn proxies off. \
                     This is said once."
                        .to_owned(),
                ),
            });
        }
    }

    /// Asks who `cookie` belongs to, through the proxies when they are on.
    pub(crate) async fn validate_session(
        &self,
        account: AccountId,
        cookie: &SecretString,
    ) -> Result<Result<NewLogin, ApiError>, EngineError> {
        let (how, list, key) = self.store.read(|data| {
            (
                data.settings.proxies.clone(),
                data.secrets.proxies.clone(),
                data.secrets.webshare_api_key.clone(),
            )
        })?;
        if !how.on() {
            return Ok(self.api.validate(cookie).await);
        }
        match how.source {
            ProxySource::List => self.check_through_list(account, cookie, &how, list).await,
            ProxySource::WebShare => {
                self.check_through_webshare(account, cookie, &how, key)
                    .await
            }
        }
    }

    async fn check_through_list(
        &self,
        account: AccountId,
        cookie: &SecretString,
        how: &ProxySettings,
        list: Option<SecretString>,
    ) -> Result<Result<NewLogin, ApiError>, EngineError> {
        // A saved list that cannot be read is no reason to go direct.
        let Ok(list) = parse_list(list.as_ref().map_or("", |l| l.expose().as_str())) else {
            return Ok(Err(ApiError::Network(NetworkFailure::Connect)));
        };
        // With an empty list the checks go the ordinary way, as when off.
        if list.is_empty() {
            return Ok(self.api.validate(cookie).await);
        }
        let order = self.proxying().order(&list, how.mode, account);
        let mut route: Vec<_> = order.iter().map(|at| Some(list[*at].clone())).collect();
        if how.allow_direct_fallback {
            route.push(None);
        }
        let via = self.api.validate_via(cookie, &route).await;
        let reached = !matches!(via.answer, Err(ApiError::Network(_)));
        let mut lost = Vec::new();
        {
            let mut state = self.proxying();
            for (place, hop) in route.iter().enumerate().take(via.failed.len() + 1) {
                let Some(proxy) = hop else { continue };
                let address = proxy.expose();
                if via.failed.contains(&place) {
                    if !state.is_dead(proxy) {
                        state.dead.push(proxy.clone());
                        lost.push(shown(address).to_owned());
                    }
                } else if reached {
                    state.dead.retain(|dead| dead.expose() != address);
                    if how.mode == ProxyMode::Sticky {
                        state.stuck.insert(account, proxy.clone());
                    }
                }
            }
        }
        for server in lost {
            tracing::warn!("a proxy could not be reached");
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: format!("The proxy {server} could not be used."),
                next_step: Some("Check it in Settings, Proxies. This is said once.".to_owned()),
            });
        }
        Ok(via.answer)
    }

    /// One check through a WebShare residential exit of this account's own.
    async fn check_through_webshare(
        &self,
        account: AccountId,
        cookie: &SecretString,
        how: &ProxySettings,
        key: Option<SecretString>,
    ) -> Result<Result<NewLogin, ApiError>, EngineError> {
        // No key: the checks go the ordinary way, as with an empty list.
        let Some(key) = key else {
            return Ok(self.api.validate(cookie).await);
        };
        let config = match self.webshare_config(&key).await {
            Ok(config) => config,
            Err(error) => {
                if !how.allow_direct_fallback {
                    self.say_webshare_failed(webshare_why(&error));
                }
                return Ok(self
                    .direct_if_allowed(cookie, how.allow_direct_fallback, error)
                    .await);
            }
        };
        let country = webshare_country(&how.webshare_country);
        if !config.countries.is_empty() && !config.countries.iter().any(|c| c == &country) {
            let error = ApiError::InvalidInput("WebShare has no addresses in that country.");
            if !how.allow_direct_fallback {
                self.say_webshare_failed(webshare_why(&error));
            }
            return Ok(self
                .direct_if_allowed(cookie, how.allow_direct_fallback, error)
                .await);
        }
        let Some(gateway) = webshare_gateway_user(&config.username) else {
            let error = ApiError::Malformed {
                what: "WebShare config",
            };
            self.say_webshare_failed(webshare_why(&error));
            return Ok(self
                .direct_if_allowed(cookie, how.allow_direct_fallback, error)
                .await);
        };
        let relay = match self
            .webshare_relay(account, &gateway, &config, &country)
            .await
        {
            Ok(relay) => relay,
            Err(_) => {
                let error = ApiError::Network(NetworkFailure::Connect);
                if !how.allow_direct_fallback {
                    self.say_webshare_failed("The WebShare gateway could not be reached.");
                }
                return Ok(self
                    .direct_if_allowed(cookie, how.allow_direct_fallback, error)
                    .await);
            }
        };
        let mut route = vec![Some(SecretString::new(relay.url()))];
        if how.allow_direct_fallback {
            route.push(None);
        }
        let via = self.api.validate_via(cookie, &route).await;
        let proxy_failed = via.failed.contains(&0);
        if proxy_failed {
            // Drop this exit, and read the config again next time in case the
            // gateway's credentials changed.
            let mut state = self.proxying();
            state.rentals.remove(&account);
            state.webshare = None;
            if !how.allow_direct_fallback {
                drop(state);
                self.say_webshare_failed("The WebShare exit could not be reached.");
            }
        }
        Ok(via.answer)
    }

    /// The direct check when the user allowed it, else the error.
    async fn direct_if_allowed(
        &self,
        cookie: &SecretString,
        allowed: bool,
        error: ApiError,
    ) -> Result<NewLogin, ApiError> {
        if allowed {
            self.api.validate(cookie).await
        } else {
            Err(error)
        }
    }

    /// The WebShare config for `key`, read once while the app runs.
    async fn webshare_config(&self, key: &SecretString) -> Result<WebShareConfig, ApiError> {
        {
            let state = self.proxying();
            if let Some(cached) = &state.webshare
                && cached.key.expose() == key.expose()
            {
                return Ok(cached.config.clone());
            }
        }
        let config = self.api.config(key).await?;
        let mut state = self.proxying();
        state.webshare = Some(Cached {
            key: key.clone(),
            config: config.clone(),
        });
        Ok(config)
    }

    /// The running relay for this account's WebShare exit, started when first
    /// needed and kept while the app runs.
    async fn webshare_relay(
        &self,
        account: AccountId,
        gateway: &str,
        config: &WebShareConfig,
        country: &str,
    ) -> std::io::Result<Arc<Relay>> {
        {
            let state = self.proxying();
            if let Some(rented) = state.rentals.get(&account)
                && rented.country == country
            {
                return Ok(Arc::clone(&rented.relay));
            }
        }
        let session = self.proxying().take_session();
        let lease = Lease {
            host: WEBSHARE_GATEWAY_HOST.to_owned(),
            port: WEBSHARE_GATEWAY_PORT,
            username: webshare_lease_username(gateway, country, session),
            password: config.password.clone(),
        };
        let relay = Arc::new(Relay::start(&lease).await?);
        let mut state = self.proxying();
        // Another check for this account may have started one meanwhile.
        if let Some(rented) = state.rentals.get(&account)
            && rented.country == country
        {
            return Ok(Arc::clone(&rented.relay));
        }
        state.rentals.insert(
            account,
            Rented {
                relay: Arc::clone(&relay),
                country: country.to_owned(),
            },
        );
        Ok(relay)
    }
}

#[cfg(test)]
#[path = "proxies_tests.rs"]
mod tests;
