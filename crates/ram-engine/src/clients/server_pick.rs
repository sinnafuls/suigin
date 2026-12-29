//! The server a group's accounts are sent to, chosen when the first of them
//! starts and again once it is full.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

use async_trait::async_trait;
use ram_core::Credential;
use ram_core::groups::ServerStrategy;
use ram_core::roblox::{GameServer, JoinProbe, ServerOrder};
use ram_core::server_pick::rank;
use ram_core::settings::LaunchSettings;
use ram_core::{AccountId, ApiError, Event, JobId, JoinTarget, PlaceId, Severity};
use uuid::Uuid;

use super::{Clients, Goal, lock};
use crate::{Engine, EngineError};

/// Pages of the server list read for one account, at most.
// shortcut: a fitting server, or the one chosen before, can lie past these
// pages in a very large game; upgrade when users report a group being split.
const PAGES: u32 = 3;
/// Servers whose region is asked for one account, at most.
const PROBES: usize = 8;

/// The region of an address, as the lookup service tells it.
pub enum Located {
    Region(String),
    Unknown,
    /// The service asked for fewer requests.
    Limited,
}

#[async_trait]
pub trait RegionLookup: Send + Sync {
    async fn region(&self, address: &str, format: &str, ip: IpAddr) -> Located;
}

/// What is remembered about one group until it is launched again.
#[derive(Default)]
pub(super) struct Aim {
    /// The accounts of the launch that are still to be sent, and their game.
    waiting: HashMap<AccountId, PlaceId>,
    /// What the choices below were made with.
    made_with: (ServerStrategy, String),
    chosen: HashMap<PlaceId, JobId>,
    /// Whether a server is in the wanted region, so that none is asked twice.
    in_region: HashMap<JobId, bool>,
    said: bool,
}

struct Region {
    lookup: Arc<dyn RegionLookup>,
    address: String,
    format: String,
    wanted: String,
}

impl Engine {
    /// Gives the engine the region lookup. Without it a group's region is not
    /// looked at.
    pub fn locate_with(&self, lookup: Arc<dyn RegionLookup>) {
        if let Some(clients) = &self.clients {
            // Given once, at start.
            let _ = clients.regions.set(lookup);
        }
    }

    /// Called before the jobs of a group launch are queued.
    pub(super) fn aim_group(&self, clients: &Clients, group: &str, jobs: &[(AccountId, Goal)]) {
        let waiting = self.store.read(|data| {
            let games = jobs.iter().filter_map(|(id, goal)| match goal.target {
                JoinTarget::Place { place } if !data.grouping.pooled(group, *id) => {
                    Some((*id, place))
                }
                _ => None,
            });
            games.collect()
        });
        let aim = Aim {
            waiting: waiting.unwrap_or_default(),
            ..Aim::default()
        };
        lock(&clients.aims).insert(group.to_owned(), aim);
    }

    /// The server the group's strategy gives the account. `None` leaves the
    /// join as it would be without one.
    pub(super) async fn group_server(
        &self,
        clients: &Clients,
        account: AccountId,
        who: &Credential,
        goal: &Goal,
        settings: &LaunchSettings,
    ) -> Result<Option<JoinTarget>, EngineError> {
        let (Some(group), JoinTarget::Place { place }) = (&goal.group, &goal.target) else {
            return Ok(None);
        };
        let place = *place;
        let (strategy, wanted, regions) = self.store.read(|data| {
            let config = data.grouping.config(group);
            let config = config.filter(|_| !data.grouping.pooled(group, account));
            let strategy = config.map_or(ServerStrategy::Off, |c| c.server_strategy);
            let wanted = config.map_or_else(String::new, |c| c.server_region.trim().to_lowercase());
            (strategy, wanted, data.settings.regions.clone())
        })?;
        if strategy == ServerStrategy::Off {
            return Ok(None);
        }
        let usable = regions.on()
            && ram_core::settings::RegionSettings::usable_address(&regions.lookup_address);
        let region = clients
            .regions
            .get()
            .filter(|_| usable && !wanted.is_empty());
        let region = region.map(|lookup| Region {
            lookup: Arc::clone(lookup),
            address: regions.lookup_address,
            format: regions.format,
            wanted: wanted.clone(),
        });
        let (mut current, mut in_region) = {
            let mut aims = lock(&clients.aims);
            let aim = aims.entry(group.clone()).or_default();
            if aim.made_with != (strategy, wanted.clone()) {
                aim.made_with = (strategy, wanted);
                aim.chosen.clear();
                aim.in_region.clear();
            }
            (aim.chosen.get(&place).copied(), aim.in_region.clone())
        };
        let server = |job| JoinTarget::Server { place, job };
        let order = match strategy {
            ServerStrategy::BestFit | ServerStrategy::Fullest => ServerOrder::MostPlayersFirst,
            _ => ServerOrder::FewestPlayersFirst,
        };
        // A sorted list has its best server on the first page with any.
        let enough = match strategy {
            _ if region.is_some() => PROBES,
            ServerStrategy::Random => usize::MAX,
            _ => 1,
        };
        // How many are still to join this game, this account among them.
        let need = || {
            let aims = lock(&clients.aims);
            let waiting = aims.get(group).into_iter().flat_map(|a| &a.waiting);
            let others = waiting
                .filter(|&(&id, &at)| id != account && at == place && clients.queue.knows(id));
            u32::try_from(others.count() + 1).unwrap_or(u32::MAX)
        };
        let random = |n: usize| (Uuid::new_v4().as_u128() % n.max(1) as u128) as usize;
        let mut servers: Vec<GameServer> = Vec::new();
        let mut cursor = None;
        for page in 0..PAGES {
            if page > 0 {
                tokio::time::sleep(settings.delay).await;
            }
            let found = self.api.servers(Some(who), place, order, cursor.as_deref());
            match found.await {
                Ok(found) => {
                    servers.extend(found.items);
                    cursor = found.next;
                }
                // The server chosen before is as good as any that is known.
                Err(error) => match current {
                    Some(job) => return Ok(Some(server(job))),
                    // The queue slows down and the launch can be retried.
                    None if matches!(error, ApiError::RateLimited { .. }) => {
                        return Err(error.into());
                    }
                    None => {
                        tracing::warn!(%error, "the server list could not be read");
                        break;
                    }
                },
            }
            if let Some(found) = servers.iter().find(|s| Some(s.job) == current) {
                if found.playing < found.max_players {
                    self.aimed(clients, group, account, place, current, in_region);
                    return Ok(Some(server(found.job)));
                }
                current = None;
            }
            if current.is_none() && rank(&servers, strategy, need(), random).len() >= enough
                || cursor.is_none()
            {
                break;
            }
        }
        let mut chosen = None;
        let mut asked = 0;
        for candidate in rank(&servers, strategy, need(), random) {
            let job = candidate.job;
            let Some(region) = &region else {
                chosen = Some(job);
                break;
            };
            let fits = match in_region.get(&job) {
                Some(&fits) => fits,
                None if asked == PROBES => continue,
                None => {
                    asked += 1;
                    let probe = match self.probe_server(account, place, job).await {
                        Ok(probe) => probe,
                        Err(error @ EngineError::Api(ApiError::RateLimited { .. })) => {
                            return Err(error);
                        }
                        Err(_) => continue,
                    };
                    let JoinProbe::Reachable { address: Some(ip) } = probe else {
                        continue;
                    };
                    let lookup = &region.lookup;
                    match lookup.region(&region.address, &region.format, ip).await {
                        Located::Region(words) => {
                            let fits = words.to_lowercase().contains(&region.wanted);
                            in_region.insert(job, fits);
                            fits
                        }
                        Located::Unknown => continue,
                        Located::Limited => break,
                    }
                }
            };
            if fits {
                chosen = Some(job);
                break;
            }
        }
        self.aimed(clients, group, account, place, chosen, in_region);
        Ok(chosen.map(server))
    }

    /// Remembers what was chosen for the next account, and says once when
    /// nothing fits.
    fn aimed(
        &self,
        clients: &Clients,
        group: &str,
        account: AccountId,
        place: PlaceId,
        chosen: Option<JobId>,
        in_region: HashMap<JobId, bool>,
    ) {
        let say = {
            let mut aims = lock(&clients.aims);
            let aim = aims.entry(group.to_owned()).or_default();
            aim.waiting.remove(&account);
            aim.in_region = in_region;
            match chosen {
                Some(job) => aim.chosen.insert(place, job),
                None => aim.chosen.remove(&place),
            };
            chosen.is_none() && !std::mem::replace(&mut aim.said, true)
        };
        if say {
            self.emit(Event::Notice {
                severity: Severity::Info,
                message: "No public server fits the group, so the game is joined the ordinary way."
                    .to_owned(),
                next_step: Some("This is said once for each launch of the group.".to_owned()),
            });
        }
    }
}
