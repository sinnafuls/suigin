//! Which proxies a session check goes through. Only session checks do: every
//! other request goes the ordinary way.

use std::collections::HashMap;

use ram_core::error::NetworkFailure;
use ram_core::proxy::parse_list;
use ram_core::roblox::NewLogin;
use ram_core::settings::{ProxyMode, ProxySettings};
use ram_core::{AccountId, ApiError, Event, SecretString, Severity};
use uuid::Uuid;

use crate::{Engine, EngineError};

/// Proxies tried for one check.
pub(crate) const MOST_TRIES: usize = 3;

/// What is kept while the app runs.
#[derive(Default)]
pub(crate) struct State {
    next: usize,
    /// The proxy of each account, in sticky mode.
    stuck: HashMap<AccountId, SecretString>,
    /// Proxies that could not be reached, each said once.
    dead: Vec<SecretString>,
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
}

/// A proxy without its user and password.
fn shown(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    rest.rsplit_once('@').map_or(rest, |(_, server)| server)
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

    fn proxying(&self) -> std::sync::MutexGuard<'_, State> {
        let state = self.proxy_state.lock();
        state.unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Asks who `cookie` belongs to, through the proxies when they are on.
    pub(crate) async fn validate_session(
        &self,
        account: AccountId,
        cookie: &SecretString,
    ) -> Result<Result<NewLogin, ApiError>, EngineError> {
        let (how, list): (ProxySettings, _) = self
            .store
            .read(|data| (data.settings.proxies, data.secrets.proxies.clone()))?;
        // A saved list that cannot be read is no reason to go direct.
        let Ok(list) = parse_list(list.as_ref().map_or("", |l| l.expose().as_str())) else {
            return Ok(Err(ApiError::Network(NetworkFailure::Connect)));
        };
        // With an empty list the checks go the ordinary way, as when off.
        if !how.on() || list.is_empty() {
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
}

#[cfg(test)]
#[path = "proxies_tests.rs"]
mod tests;
