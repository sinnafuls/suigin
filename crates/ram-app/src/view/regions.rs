//! Where the listed servers are. Roblox is asked for a server's IP address as
//! the chosen account, and the lookup service names the place. Here only on a
//! press; a group that names a region asks when it is launched.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

use ram_core::roblox::{GameServer, JoinProbe};
use ram_core::{AccountId, ApiError, Explain, Explanation, JobId, PlaceId};
use ram_engine::{Engine, EngineError};
use tokio::sync::oneshot;
use tokio::task::JoinSet;

use crate::app::App;
use crate::background::update;
use crate::services::region::{Answer, Lookup, Place, words};

/// Servers asked about at the same time.
const AT_ONCE: usize = 2;

/// Places found this session, by IP address.
type Cache = Arc<Mutex<HashMap<IpAddr, Place>>>;

enum Spot {
    Asking,
    At(IpAddr),
    Unknown,
}

struct Run {
    serial: u64,
    /// Dropping it stops the run.
    _stop: oneshot::Sender<()>,
}

#[derive(Default)]
pub(crate) struct Regions {
    pub lookup: Lookup,
    cache: Cache,
    /// The lookup address the cache was filled from.
    from: String,
    spots: HashMap<JobId, Spot>,
    run: Option<Run>,
    /// Why the last run stopped early.
    pub stopped: Option<Explanation>,
}

impl Regions {
    pub fn running(&self) -> bool {
        self.run.is_some()
    }

    /// Stops asking. What is already known stays.
    pub fn stop(&mut self) {
        self.run = None;
        self.spots.retain(|_, spot| !matches!(spot, Spot::Asking));
    }

    /// Stops and forgets why the last run ended.
    pub fn leave(&mut self) {
        self.stop();
        self.stopped = None;
    }

    /// What a server's row says, or nothing when it was not asked about.
    pub fn words(&self, job: JobId, format: &str) -> Option<String> {
        Some(match self.spots.get(&job)? {
            Spot::Asking => "\u{2026}".to_owned(),
            Spot::Unknown => "Unknown".to_owned(),
            Spot::At(ip) => self
                .cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(ip)
                .map_or_else(|| "Unknown".to_owned(), |place| words(format, place)),
        })
    }

    /// Orders the servers by place, those without one last.
    pub fn sort(&self, servers: &mut [GameServer], format: &str) {
        servers.sort_by_cached_key(|server| {
            let words = self.words(server.job, format);
            let known = words.filter(|w| w != "Unknown");
            (known.is_none(), known)
        });
    }
}

/// How one server's run ended when the rest must not be asked.
enum Stop {
    Roblox(EngineError),
    Service,
}

async fn one(
    engine: Arc<Engine>,
    lookup: Lookup,
    cache: Cache,
    address: Arc<str>,
    viewer: AccountId,
    place: PlaceId,
    job: JobId,
) -> Result<(JobId, Option<IpAddr>), Stop> {
    let probe = engine.probe_server(viewer, place, job).await;
    let JoinProbe::Reachable { address: Some(ip) } = probe.map_err(Stop::Roblox)? else {
        return Ok((job, None));
    };
    let known = |cache: &Cache| {
        cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&ip)
    };
    if known(&cache) {
        return Ok((job, Some(ip)));
    }
    match lookup.place(&address, ip).await {
        Answer::Found(found) => {
            cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(ip, found);
            Ok((job, Some(ip)))
        }
        Answer::Unknown => Ok((job, None)),
        Answer::Limited => Err(Stop::Service),
    }
}

impl App {
    /// The "Show regions" button: asks about the listed servers that have no
    /// place yet.
    pub(crate) fn show_regions(&mut self, place: PlaceId, jobs: Vec<JobId>) {
        if !self.settings.regions.on() || self.games.regions.running() || self.warn_held() {
            return;
        }
        let settings = &self.settings.regions;
        let Some(&viewer) = self.joiners().first() else {
            return self.warn(
                "No account is chosen.",
                "Choose who is joining at the top, or select accounts on the Accounts page.",
            );
        };
        let address: Arc<str> = settings.lookup_address.as_str().into();
        let serial = self.next_serial();
        let (stop, stopped) = oneshot::channel::<()>();
        let regions = &mut self.games.regions;
        if *regions.from != *address {
            regions.from = address.as_ref().to_owned();
            regions.cache = Cache::default();
            regions.spots.clear();
        }
        let jobs: Vec<JobId> = jobs
            .into_iter()
            .filter(|job| !matches!(regions.spots.get(job), Some(Spot::At(_))))
            .collect();
        if jobs.is_empty() {
            return;
        }
        for &job in &jobs {
            regions.spots.insert(job, Spot::Asking);
        }
        regions.stopped = None;
        regions.run = Some(Run {
            serial,
            _stop: stop,
        });
        let (lookup, cache) = (regions.lookup.clone(), Arc::clone(&regions.cache));
        let engine = Arc::clone(&self.engine);
        let poster = self.background.poster.clone();
        self.background.runtime.spawn(async move {
            let work = async {
                // Dropping the set abandons what is still being asked.
                let mut asking = JoinSet::new();
                let mut jobs = jobs.into_iter();
                loop {
                    while asking.len() < AT_ONCE {
                        let Some(job) = jobs.next() else { break };
                        asking.spawn(one(
                            Arc::clone(&engine),
                            lookup.clone(),
                            Arc::clone(&cache),
                            Arc::clone(&address),
                            viewer,
                            place,
                            job,
                        ));
                    }
                    match asking.join_next().await {
                        Some(Ok(Ok((job, ip)))) => poster.post(update(move |app| {
                            app.region_found(serial, job, ip);
                        })),
                        Some(Ok(Err(why))) => return Some(why),
                        Some(Err(_)) => {}
                        None => return None,
                    }
                }
            };
            let ended = tokio::select! {
                biased;
                _ = stopped => return,
                ended = work => ended,
            };
            poster.post(update(move |app| app.regions_ended(serial, ended)));
        });
    }

    fn current_run(&self, serial: u64) -> bool {
        self.games
            .regions
            .run
            .as_ref()
            .is_some_and(|run| run.serial == serial)
    }

    fn region_found(&mut self, serial: u64, job: JobId, ip: Option<IpAddr>) {
        if self.current_run(serial) {
            let spot = ip.map_or(Spot::Unknown, Spot::At);
            self.games.regions.spots.insert(job, spot);
        }
    }

    fn regions_ended(&mut self, serial: u64, ended: Option<Stop>) {
        if !self.current_run(serial) {
            return;
        }
        self.games.regions.stop();
        self.games.regions.stopped = match ended {
            None => None,
            Some(Stop::Service) => Some(Explanation {
                message: "The lookup service limits requests, so the rest were not asked."
                    .to_owned(),
                next_step: "Wait a while, then press Show regions again.".to_owned(),
            }),
            Some(Stop::Roblox(error)) => {
                self.note_limit(&error);
                let mut why = error.explain();
                if matches!(error, EngineError::Api(ApiError::RateLimited { .. })) {
                    why.message = "Roblox limits requests, so the rest were not asked.".to_owned();
                }
                Some(why)
            }
        };
    }
}
