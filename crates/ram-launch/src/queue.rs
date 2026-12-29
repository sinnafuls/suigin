//! One launch at a time, paced, with progress reported per account.
//!
//! The queue knows nothing about Roblox: each job brings its own launch
//! function. That function should not await anything after the client has
//! started, or a cancel could be reported for a client that is running.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ram_core::instance::ProcessKey;
use ram_core::{AccountId, ApiError, Event, Explain, Explanation, LaunchError, LaunchStage};
use time::OffsetDateTime;
use tokio::sync::Notify;
use tokio::task::{AbortHandle, JoinError, JoinHandle};
use tokio::time::Instant;

/// Receives [`Event::Launch`] and [`Event::QueuePaused`], in order. It must not
/// block or call back into the queue.
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

type Outcome = Result<Option<ProcessKey>, LaunchError>;
type LaunchFuture = Pin<Box<dyn Future<Output = Outcome> + Send>>;
type LaunchFn = Arc<dyn Fn(Progress) -> LaunchFuture + Send + Sync>;

/// Lets a launch function say how far it is.
#[derive(Clone)]
pub struct Progress {
    account: AccountId,
    events: EventSink,
    launched_since_queued: bool,
}

impl Progress {
    pub fn account(&self) -> AccountId {
        self.account
    }

    /// Another launch succeeded while this one waited in the queue.
    pub fn launched_since_queued(&self) -> bool {
        self.launched_since_queued
    }

    /// Signing in is done and the client is about to start.
    pub fn starting(&self) {
        emit(&self.events, self.account, LaunchStage::Starting);
    }
}

fn emit(events: &EventSink, account: AccountId, stage: LaunchStage) {
    events(Event::Launch { account, stage });
}

/// A nonsense `Retry-After` must not overflow the clock.
pub const LONGEST_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

struct Job {
    account: AccountId,
    launch: LaunchFn,
    /// `State::launched` when it was queued.
    queued_at: u64,
}

struct Careful {
    until: Instant,
    apart: Duration,
    lasting: Duration,
}

struct State {
    pending: VecDeque<Job>,
    running: Option<(AccountId, AbortHandle)>,
    failed: Vec<Job>,
    paused: bool,
    /// How many launches have succeeded.
    launched: u64,
    /// The wanted delay, and the most it may grow to.
    delay: Duration,
    max_delay: Duration,
    /// The delay in use, stretched by rate limits.
    current: Duration,
    ready_at: Instant,
    /// Roblox refused a sign-in lately: until then launches are at least this
    /// far apart.
    careful: Option<Careful>,
    /// The least time between two launches of one account.
    gap: Option<Duration>,
    /// When each account was last launched.
    // shortcut: kept in memory, so a restart of the app forgets it; upgrade when
    // users restart within the gap and expect it to hold.
    last: HashMap<AccountId, Instant>,
    /// Jobs announced as held back, with the time told.
    held: HashMap<AccountId, Instant>,
}

impl State {
    fn knows(&self, account: AccountId) -> bool {
        self.running.as_ref().is_some_and(|(id, _)| *id == account)
            || self.pending.iter().any(|job| job.account == account)
    }

    /// Until when the account may not be launched again.
    fn held_until(&self, account: AccountId, now: Instant) -> Option<Instant> {
        let until = self.last.get(&account)?.checked_add(self.gap?)?;
        (until > now).then_some(until)
    }

    /// Sets when the next launch may start.
    fn pace(&mut self, outcome: Option<&Outcome>) {
        // A wait Roblox asked for is honoured even past `max_delay`.
        let mut asked = Duration::ZERO;
        match outcome {
            Some(Err(LaunchError::Api(ApiError::RateLimited { retry_after }))) => {
                asked = retry_after.unwrap_or_default().min(LONGEST_WAIT);
                self.current = self
                    .current
                    .saturating_mul(2)
                    .max(Duration::from_secs(1))
                    .max(asked)
                    .min(self.max_delay.max(self.delay));
            }
            Some(Ok(_)) => self.current = (self.current / 2).max(self.delay),
            _ => {}
        }
        let now = Instant::now();
        self.careful = self.careful.take().filter(|c| c.until > now);
        let mut apart = Duration::ZERO;
        if let Some(careful) = &mut self.careful {
            apart = careful.apart;
            // Not over while launches still wait, or the rest would go out as
            // fast as the ones that were refused.
            if !self.pending.is_empty() {
                careful.until = now + careful.lasting;
            }
        }
        // Never sooner than a wait that is already running.
        self.ready_at = self.ready_at.max(now + self.current.max(asked).max(apart));
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Notify,
    events: EventSink,
    /// The last stage announced for each account.
    stages: Arc<Mutex<HashMap<AccountId, LaunchStage>>>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Dropping it cancels the running launch and forgets the rest.
pub struct LaunchQueue {
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

impl LaunchQueue {
    /// Must be called inside a tokio runtime. `delay` separates launches;
    /// `max_delay` bounds how far rate limits stretch it.
    pub fn new(delay: Duration, max_delay: Duration, events: EventSink) -> Self {
        let stages = Arc::new(Mutex::new(HashMap::new()));
        let latest = Arc::clone(&stages);
        // Noted before it is sent, so that `stages` is never behind the events.
        let events: EventSink = Arc::new(move |event| {
            if let Event::Launch { account, stage } = &event {
                let mut latest = latest.lock().unwrap_or_else(PoisonError::into_inner);
                latest.insert(*account, stage.clone());
            }
            events(event);
        });
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                pending: VecDeque::new(),
                running: None,
                failed: Vec::new(),
                paused: false,
                launched: 0,
                delay,
                max_delay,
                current: delay,
                ready_at: Instant::now(),
                careful: None,
                gap: None,
                last: HashMap::new(),
                held: HashMap::new(),
            }),
            changed: Notify::new(),
            events,
            stages,
        });
        let worker = tokio::spawn(work(Arc::clone(&shared)));
        Self { shared, worker }
    }

    /// Where every account queued so far stands, for a listener that missed
    /// events.
    pub fn stages(&self) -> HashMap<AccountId, LaunchStage> {
        let stages = self.shared.stages.lock();
        stages.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Takes effect from the next launch that finishes.
    pub fn set_delays(&self, delay: Duration, max_delay: Duration) {
        let mut state = self.shared.state();
        let stretched = state.current > state.delay;
        state.delay = delay;
        state.max_delay = max_delay;
        state.current = if stretched {
            state.current.min(max_delay).max(delay)
        } else {
            delay
        };
    }

    /// Roblox refused a client's sign-in because there were too many: the next
    /// launch waits `apart`, and so does each one after it for `lasting`, or
    /// longer while launches are waiting. `max_delay` does not bound it.
    pub fn slow_down(&self, apart: Duration, lasting: Duration) {
        let mut state = self.shared.state();
        let now = Instant::now();
        state.careful = Some(Careful {
            until: now + lasting,
            apart,
            lasting,
        });
        state.ready_at = state.ready_at.max(now + apart);
        self.shared.changed.notify_one();
    }

    /// The least time between two launches of the same account. A job that
    /// is too early waits; others pass it.
    pub fn set_gap(&self, gap: Option<Duration>) {
        self.shared.state().gap = gap;
        self.shared.changed.notify_one();
    }

    /// For how long the account may not be launched again.
    pub fn held_for(&self, account: AccountId) -> Option<Duration> {
        let now = Instant::now();
        let until = self.shared.state().held_until(account, now)?;
        Some(until - now)
    }

    /// Whether a launch of this account would start at once.
    pub fn starts_at_once(&self, account: AccountId) -> bool {
        let state = self.shared.state();
        let now = Instant::now();
        !state.paused
            && state.running.is_none()
            && state.pending.is_empty()
            && state.ready_at <= now
            && state.held_until(account, now).is_none()
    }

    /// `false` when the account is already waiting or being launched.
    /// `launch` is called again by [`Self::retry_failed`].
    pub fn enqueue<F, Fut>(&self, account: AccountId, launch: F) -> bool
    where
        F: Fn(Progress) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Option<ProcessKey>, LaunchError>> + Send + 'static,
    {
        let mut state = self.shared.state();
        if state.knows(account) {
            return false;
        }
        state.failed.retain(|job| job.account != account);
        let queued_at = state.launched;
        state.pending.push_back(Job {
            account,
            queued_at,
            launch: Arc::new(move |progress| Box::pin(launch(progress))),
        });
        emit(&self.shared.events, account, LaunchStage::Queued);
        self.shared.changed.notify_one();
        true
    }

    /// Whether the account is waiting or being launched.
    pub fn knows(&self, account: AccountId) -> bool {
        self.shared.state().knows(account)
    }

    /// Reports a launch that was refused before it could be queued, so that
    /// listeners and [`Self::stages`] see how it ended.
    pub fn refuse(&self, account: AccountId, why: Explanation) {
        let state = self.shared.state();
        if !state.knows(account) {
            emit(&self.shared.events, account, LaunchStage::failed(why));
        }
    }

    /// No further launch starts until [`Self::resume`]. A running one finishes.
    pub fn pause(&self) {
        self.set_paused(true);
    }

    pub fn resume(&self) {
        self.set_paused(false);
    }

    pub fn is_paused(&self) -> bool {
        self.shared.state().paused
    }

    fn set_paused(&self, paused: bool) {
        let mut state = self.shared.state();
        if state.paused != paused {
            state.paused = paused;
            (self.shared.events)(Event::QueuePaused { paused });
            self.shared.changed.notify_one();
        }
    }

    /// `false` when the account is neither waiting nor being launched. A launch
    /// that completes before the cancel reaches it is reported as it ended.
    pub fn cancel(&self, account: AccountId) -> bool {
        let mut state = self.shared.state();
        if let Some((_, task)) = state.running.as_ref().filter(|(id, _)| *id == account) {
            task.abort();
            return true;
        }
        let Some(at) = state.pending.iter().position(|job| job.account == account) else {
            return false;
        };
        state.pending.remove(at);
        state.held.remove(&account);
        emit(&self.shared.events, account, LaunchStage::Cancelled);
        self.shared.changed.notify_one();
        true
    }

    pub fn cancel_all(&self) {
        let mut state = self.shared.state();
        if let Some((_, task)) = &state.running {
            task.abort();
        }
        state.held.clear();
        for job in state.pending.drain(..) {
            emit(&self.shared.events, job.account, LaunchStage::Cancelled);
        }
        self.shared.changed.notify_one();
    }

    /// Queues the failed launches again and returns how many.
    pub fn retry_failed(&self) -> usize {
        let mut state = self.shared.state();
        let failed = std::mem::take(&mut state.failed);
        let count = failed.len();
        for mut job in failed {
            job.queued_at = state.launched;
            emit(&self.shared.events, job.account, LaunchStage::Queued);
            state.pending.push_back(job);
        }
        self.shared.changed.notify_one();
        count
    }
}

impl Drop for LaunchQueue {
    fn drop(&mut self) {
        self.worker.abort();
        if let Some((_, task)) = &self.shared.state().running {
            task.abort();
        }
    }
}

enum Next {
    /// Nothing to do until the queue changes.
    Sleep,
    Wait(Instant),
    Run(Job, JoinHandle<Outcome>),
}

fn next(shared: &Shared, announced: &mut Option<(AccountId, Instant)>) -> Next {
    let mut state = shared.state();
    if state.paused {
        *announced = None;
        return Next::Sleep;
    }
    let now = Instant::now();
    let mut free = None;
    let mut soonest: Option<Instant> = None;
    for at in 0..state.pending.len() {
        let account = state.pending[at].account;
        let Some(until) = state.held_until(account, now) else {
            free = Some(at);
            break;
        };
        soonest = Some(soonest.map_or(until, |soonest| soonest.min(until)));
        if state.held.insert(account, until) != Some(until) {
            let stage = LaunchStage::Waiting {
                until: OffsetDateTime::now_utc() + (until - now),
                rate_limited: false,
            };
            emit(&shared.events, account, stage);
        }
    }
    let Some(at) = free else {
        return soonest.map_or(Next::Sleep, Next::Wait);
    };
    let head = state.pending[at].account;
    let ready_at = state.ready_at;
    let remaining = ready_at.saturating_duration_since(Instant::now());
    if !remaining.is_zero() {
        if *announced != Some((head, ready_at)) {
            *announced = Some((head, ready_at));
            let stage = LaunchStage::Waiting {
                until: OffsetDateTime::now_utc() + remaining,
                rate_limited: state.current > state.delay,
            };
            emit(&shared.events, head, stage);
        }
        return Next::Wait(ready_at);
    }
    let Some(job) = state.pending.remove(at) else {
        return Next::Sleep;
    };
    emit(&shared.events, job.account, LaunchStage::Authenticating);
    let progress = Progress {
        account: job.account,
        events: Arc::clone(&shared.events),
        launched_since_queued: state.launched != job.queued_at,
    };
    let launch = Arc::clone(&job.launch);
    // Its own task, so that it can be cancelled and a panic stays inside it.
    let task = tokio::spawn(async move { launch(progress).await });
    state.running = Some((job.account, task.abort_handle()));
    Next::Run(job, task)
}

fn finish(shared: &Shared, job: Job, result: Result<Outcome, JoinError>) {
    let mut state = shared.state();
    state.running = None;
    let account = job.account;
    let stage = match result {
        Ok(outcome) => {
            state.pace(Some(&outcome));
            match outcome {
                Ok(process) => {
                    state.launched += 1;
                    state.last.insert(account, Instant::now());
                    LaunchStage::Started { process }
                }
                Err(LaunchError::Cancelled) => LaunchStage::Cancelled,
                Err(error) => {
                    state.failed.push(job);
                    LaunchStage::failed(error.explain())
                }
            }
        }
        Err(error) => {
            state.pace(None);
            if error.is_cancelled() {
                LaunchStage::Cancelled
            } else {
                state.failed.push(job);
                LaunchStage::Failed {
                    message: "The launch stopped unexpectedly.".to_owned(),
                    next_step: "Try again. If it keeps happening, report it with the log file."
                        .to_owned(),
                }
            }
        }
    };
    emit(&shared.events, account, stage);
}

async fn work(shared: Arc<Shared>) {
    let mut announced = None;
    loop {
        // `notify_one` keeps a permit, so a change made meanwhile is not lost.
        match next(&shared, &mut announced) {
            Next::Sleep => shared.changed.notified().await,
            Next::Wait(until) => tokio::select! {
                () = tokio::time::sleep_until(until) => {}
                () = shared.changed.notified() => {}
            },
            Next::Run(job, task) => {
                let result = task.await;
                finish(&shared, job, result);
            }
        }
    }
}

#[cfg(test)]
#[path = "gap_tests.rs"]
mod gap_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    const SECOND: Duration = Duration::from_secs(1);

    struct Harness {
        queue: LaunchQueue,
        events: UnboundedReceiver<Event>,
        /// Account and time of every call of a launch function.
        calls: Arc<Mutex<Vec<(AccountId, Duration)>>>,
        start: Instant,
    }

    impl Harness {
        fn new(delay: u64, max_delay: u64) -> Self {
            let (sender, events) = unbounded_channel();
            let sink: EventSink = Arc::new(move |event| {
                let _ = sender.send(event);
            });
            Self {
                queue: LaunchQueue::new(SECOND * delay as u32, SECOND * max_delay as u32, sink),
                events,
                calls: Arc::default(),
                start: Instant::now(),
            }
        }

        /// A job that takes `takes` seconds and then answers from `script`,
        /// succeeding once that is used up.
        fn job(&self, takes: u64, script: Vec<LaunchError>) -> (AccountId, bool) {
            let account = AccountId::random();
            (account, self.job_for(account, takes, script))
        }

        fn job_for(&self, account: AccountId, takes: u64, script: Vec<LaunchError>) -> bool {
            let calls = Arc::clone(&self.calls);
            let script = Arc::new(Mutex::new(VecDeque::from(script)));
            let start = self.start;
            self.queue.enqueue(account, move |progress| {
                calls.lock().unwrap().push((account, start.elapsed()));
                let script = Arc::clone(&script);
                async move {
                    tokio::time::sleep(SECOND * takes as u32).await;
                    progress.starting();
                    match script.lock().unwrap().pop_front() {
                        Some(error) => Err(error),
                        None => Ok(None),
                    }
                }
            })
        }

        fn times(&self) -> Vec<u64> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(_, at)| at.as_secs())
                .collect()
        }

        fn stages(&mut self) -> Vec<(AccountId, LaunchStage)> {
            std::iter::from_fn(|| self.events.try_recv().ok())
                .filter_map(|event| match event {
                    Event::Launch { account, stage } => Some((account, stage)),
                    _ => None,
                })
                .collect()
        }

        /// Lets virtual time run until everything has happened.
        async fn settle(&self) {
            tokio::time::sleep(SECOND * 10_000).await;
        }
    }

    fn rate_limited(retry_after: Option<u64>) -> LaunchError {
        LaunchError::Api(ApiError::RateLimited {
            retry_after: retry_after.map(|s| SECOND * s as u32),
        })
    }

    fn of(account: AccountId, stages: &[(AccountId, LaunchStage)]) -> Vec<&LaunchStage> {
        stages
            .iter()
            .filter(|(id, _)| *id == account)
            .map(|(_, stage)| stage)
            .collect()
    }

    fn last(account: AccountId, stages: &[(AccountId, LaunchStage)]) -> &LaunchStage {
        of(account, stages).last().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn stages_arrive_in_order_and_launches_are_spaced() {
        let mut h = Harness::new(8, 120);
        let (a, _) = h.job(2, vec![]);
        let (b, _) = h.job(2, vec![]);
        h.settle().await;
        assert_eq!(h.times(), [0, 10]);
        let stages = h.stages();
        let started = LaunchStage::Started { process: None };
        assert_eq!(
            of(a, &stages),
            [
                &LaunchStage::Queued,
                &LaunchStage::Authenticating,
                &LaunchStage::Starting,
                &started
            ]
        );
        assert!(matches!(
            of(b, &stages)[1],
            LaunchStage::Waiting {
                rate_limited: false,
                ..
            }
        ));
        assert_eq!(last(b, &stages), &started);
    }

    #[tokio::test(start_paused = true)]
    async fn rate_limits_stretch_the_delay_and_success_shrinks_it() {
        let mut h = Harness::new(8, 60);
        for script in [
            vec![rate_limited(None)],
            vec![rate_limited(Some(45))],
            vec![rate_limited(Some(600))],
        ] {
            h.job(0, script);
        }
        for _ in 0..4 {
            h.job(0, vec![]);
        }
        h.settle().await;
        // Gaps: 16 (doubled), 45 and 600 (retry_after, the second past the
        // ceiling), then down from the ceiling of 60: 30, 15, 8.
        assert_eq!(h.times(), [0, 16, 61, 661, 691, 706, 714]);
        assert!(h.stages().iter().any(|(_, stage)| matches!(
            stage,
            LaunchStage::Waiting {
                rate_limited: true,
                ..
            }
        )));
    }

    #[tokio::test(start_paused = true)]
    async fn a_shorter_delay_applies_at_once_but_keeps_a_rate_limit() {
        let h = Harness::new(8, 60);
        h.queue.set_delays(SECOND, SECOND * 60);
        h.job(0, vec![rate_limited(Some(20))]);
        h.job(0, vec![LaunchError::ClientNotFound]);
        tokio::time::sleep(SECOND).await;
        // Still 20 seconds after a change made while rate limited.
        h.queue.set_delays(SECOND * 2, SECOND * 60);
        h.job(0, vec![]);
        h.settle().await;
        assert_eq!(h.times(), [0, 20, 40]);

        let mut h = Harness::new(8, 60);
        h.queue.set_delays(SECOND, SECOND * 60);
        h.job(0, vec![LaunchError::ClientNotFound]);
        h.job(0, vec![]);
        h.settle().await;
        assert_eq!(h.times(), [0, 1]);
        assert!(!h.stages().iter().any(|(_, stage)| matches!(
            stage,
            LaunchStage::Waiting {
                rate_limited: true,
                ..
            }
        )));
    }

    #[tokio::test(start_paused = true)]
    async fn an_absurd_retry_after_does_not_kill_the_queue() {
        let h = Harness::new(8, 60);
        let endless = LaunchError::Api(ApiError::RateLimited {
            retry_after: Some(Duration::MAX),
        });
        h.job(0, vec![endless]);
        h.job(0, vec![]);
        tokio::time::sleep(LONGEST_WAIT + SECOND).await;
        assert_eq!(h.times(), [0, LONGEST_WAIT.as_secs()]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_or_panic_stops_nobody_else_and_only_failures_are_retried() {
        let mut h = Harness::new(1, 10);
        let (bad, _) = h.job(0, vec![LaunchError::ClientNotFound]);
        let (good, _) = h.job(0, vec![]);
        let broken = AccountId::random();
        h.queue.enqueue(broken, |progress| async move {
            assert!(progress.account() == AccountId::random(), "boom");
            Ok(None)
        });
        let (after, _) = h.job(0, vec![]);
        h.settle().await;
        let stages = h.stages();
        assert!(matches!(last(bad, &stages), LaunchStage::Failed { .. }));
        assert!(matches!(last(broken, &stages), LaunchStage::Failed { .. }));
        for account in [good, after] {
            assert!(matches!(
                last(account, &stages),
                LaunchStage::Started { .. }
            ));
        }

        assert_eq!(h.queue.retry_failed(), 2);
        h.settle().await;
        let stages = h.stages();
        assert!(matches!(last(bad, &stages), LaunchStage::Started { .. }));
        assert!(of(good, &stages).is_empty());
        // The panicking one failed again and can be retried again.
        assert_eq!(h.queue.retry_failed(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_account_is_not_queued_twice() {
        let h = Harness::new(1, 10);
        let (a, _) = h.job(5, vec![]);
        let (b, _) = h.job(0, vec![]);
        assert!(!h.job_for(b, 0, vec![]), "waiting");
        tokio::time::sleep(SECOND).await;
        assert!(!h.job_for(a, 0, vec![]), "running");
        h.settle().await;
        assert!(h.job_for(a, 0, vec![]), "finished");
        h.settle().await;
        assert_eq!(h.times().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn pause_holds_back_until_resume() {
        let mut h = Harness::new(1, 10);
        h.queue.pause();
        h.queue.pause();
        h.job(0, vec![]);
        h.settle().await;
        assert!(h.queue.is_paused());
        assert!(h.times().is_empty());
        h.queue.resume();
        h.settle().await;
        assert_eq!(h.times(), [10_000]);
        let pauses: Vec<_> = std::iter::from_fn(|| h.events.try_recv().ok())
            .filter_map(|event| match event {
                Event::QueuePaused { paused } => Some(paused),
                _ => None,
            })
            .collect();
        assert_eq!(pauses, [true, false]);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_one_stops_a_waiting_or_running_launch() {
        let mut h = Harness::new(1, 10);
        let (running, _) = h.job(100, vec![]);
        let (waiting, _) = h.job(0, vec![]);
        let (kept, _) = h.job(0, vec![]);
        tokio::time::sleep(SECOND).await;
        assert!(h.queue.cancel(waiting));
        assert!(h.queue.cancel(running));
        assert!(!h.queue.cancel(AccountId::random()));
        h.settle().await;
        let stages = h.stages();
        assert_eq!(last(running, &stages), &LaunchStage::Cancelled);
        assert!(!of(running, &stages).contains(&&LaunchStage::Starting));
        assert_eq!(last(waiting, &stages), &LaunchStage::Cancelled);
        assert!(matches!(last(kept, &stages), LaunchStage::Started { .. }));
        assert_eq!(h.times(), [0, 2]);
        assert_eq!(h.queue.retry_failed(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_all_empties_the_queue() {
        let mut h = Harness::new(1, 10);
        let accounts = [h.job(100, vec![]).0, h.job(0, vec![]).0, h.job(0, vec![]).0];
        tokio::time::sleep(SECOND).await;
        h.queue.cancel_all();
        h.settle().await;
        let stages = h.stages();
        for account in accounts {
            assert_eq!(last(account, &stages), &LaunchStage::Cancelled);
        }
        assert_eq!(h.times().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn failure_text_has_no_ticket() {
        let mut h = Harness::new(1, 10);
        let account = AccountId::random();
        h.queue.enqueue(account, |_| async {
            let ticket = ram_core::SecretString::from("FAKE-TICKET");
            assert!(ticket.expose().is_empty(), "boom");
            Ok(None)
        });
        h.settle().await;
        let shown = format!("{:?}", h.stages());
        assert!(
            shown.contains("Failed") && !shown.contains("FAKE-"),
            "{shown}"
        );
    }
}
