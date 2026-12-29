//! Account states, bulk checks and renewing sign-ins, with a fake clock.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use ram_core::clock::FakeClock;
use ram_core::error::NetworkFailure;
use ram_core::mock::{MemoryVault, MockApi, MockGuard, MockLauncher, MockProcesses};
use ram_core::secret::RedactedBody;
use ram_core::traits::Vault;
use ram_core::{JoinTarget, LaunchError, LaunchStage, PlaceId, StateKind, VaultError};
use time::macros::datetime;
use tokio::time::Instant;

use super::*;
use crate::refresh::{APART, DUE_AFTER, LOOK_EVERY};

mod checks;
mod protected;
mod proxies;

const NOW: OffsetDateTime = datetime!(2026-12-27 12:00 UTC);
const SECOND: std::time::Duration = std::time::Duration::from_secs(1);

struct NoImporter;

impl LegacyImporter for NoImporter {
    fn needs_password(&self, _: &Path) -> Result<bool, VaultError> {
        Ok(false)
    }
    fn preview(&self, _: &Path, _: Option<&SecretString>) -> Result<ImportPreview, VaultError> {
        Ok(ImportPreview::default())
    }
}

/// What the account file held, and whether the sign-out had been sent by then.
struct Saved {
    sent: bool,
    attempts: Vec<Option<OffsetDateTime>>,
    cookies: Vec<String>,
}

/// A vault that remembers every save and can be made to fail.
struct SpyVault {
    inner: MemoryVault,
    api: Arc<MockApi>,
    saves: Mutex<Vec<Saved>>,
    broken: AtomicBool,
    /// Fails from the moment the sign-out has been sent.
    breaks_once_sent: AtomicBool,
}

impl Vault for SpyVault {
    fn exists(&self) -> bool {
        self.inner.exists()
    }
    fn needs_password(&self) -> Result<bool, VaultError> {
        self.inner.needs_password()
    }
    fn open(&self, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open(key)
    }
    fn save(&self, data: &VaultData, key: &VaultKey) -> Result<(), VaultError> {
        let sent = self.api.calls().contains(&"sign_out_others");
        if self.broken.load(Ordering::SeqCst)
            || sent && self.breaks_once_sent.load(Ordering::SeqCst)
        {
            return Err(std::io::Error::other("full").into());
        }
        let records = data.accounts.iter();
        self.saves.lock().unwrap().push(Saved {
            sent,
            attempts: records
                .clone()
                .map(|r| r.account.last_refresh_attempt)
                .collect(),
            cookies: records
                .filter_map(|r| Some(r.cookie.as_ref()?.expose().clone()))
                .collect(),
        });
        self.inner.save(data, key)
    }
    fn backups(&self) -> Result<Vec<Backup>, VaultError> {
        self.inner.backups()
    }
    fn open_backup(&self, name: &str, key: &VaultKey) -> Result<VaultData, VaultError> {
        self.inner.open_backup(name, key)
    }
    fn reseal_backups(&self, old: &VaultKey, new: &VaultKey) -> Result<Vec<String>, VaultError> {
        self.inner.reseal_backups(old, new)
    }
}

struct Rig {
    engine: Arc<Engine>,
    api: Arc<MockApi>,
    vault: Arc<SpyVault>,
    launcher: Arc<MockLauncher>,
    ids: Vec<AccountId>,
}

fn cookie(number: usize) -> String {
    format!("FAKE-COOKIE-{number}")
}

fn place() -> JoinTarget {
    JoinTarget::Place { place: PlaceId(1) }
}

impl Rig {
    async fn new(accounts: usize) -> Self {
        let mut api = MockApi::default();
        for number in 1..=accounts {
            api = api.with_user(&cookie(number), number as u64, &format!("fake_{number}"));
        }
        let api = Arc::new(api);
        let vault = Arc::new(SpyVault {
            inner: MemoryVault::default(),
            api: api.clone(),
            saves: Mutex::default(),
            broken: AtomicBool::new(false),
            breaks_once_sent: AtomicBool::new(false),
        });
        let launcher = Arc::new(MockLauncher::default());
        let clock = Arc::new(FakeClock::new(NOW));
        let engine = Engine::build_timed(
            Store::new(vault.clone()),
            api.clone(),
            Arc::new(NoImporter),
            Some(ClientParts {
                launcher: launcher.clone(),
                guard: Arc::new(MockGuard::default()),
                processes: Arc::new(MockProcesses::default()),
                log_folder: std::env::temp_dir().join("suigin-no-logs"),
            }),
            clock,
        );
        engine.unlock(VaultKey::WindowsUser).await.unwrap();
        let mut ids = Vec::new();
        for number in 1..=accounts {
            ids.push(engine.add_by_cookie(cookie(number).into()).await.unwrap());
        }
        engine
            .edit_accounts(&ids, |a| a.last_refresh_attempt = None)
            .await
            .unwrap();
        let mut settings = engine.settings().unwrap();
        settings.launch.delay = std::time::Duration::ZERO;
        settings.launch.multi_instance = true;
        settings.launch.multi_instance_risk_accepted = true;
        engine.set_settings(settings).await.unwrap();
        api.calls.lock().unwrap().clear();
        *api.validating.lock().unwrap() = (0, 0);
        Self {
            engine,
            api,
            vault,
            launcher,
            ids,
        }
    }

    fn account(&self, at: usize) -> Account {
        let id = self.ids[at];
        let accounts = self.engine.accounts().unwrap();
        accounts.into_iter().find(|a| a.id == id).unwrap()
    }

    fn state(&self, at: usize) -> StateKind {
        self.account(at).state.kind
    }

    fn saved_cookie(&self, at: usize) -> String {
        let data = self.vault.open(&VaultKey::WindowsUser).unwrap();
        data.accounts[at].cookie.as_ref().unwrap().expose().clone()
    }

    fn count(&self, call: &str) -> usize {
        self.api.calls().iter().filter(|c| **c == call).count()
    }

    async fn set_state(&self, at: usize, kind: StateKind) {
        self.engine
            .edit_account(self.ids[at], |a| a.state.kind = kind)
            .await
            .unwrap();
    }

    async fn allow_refresh(&self, switch: bool, accepted: bool) {
        let mut settings = self.engine.settings().unwrap();
        settings.general.auto_refresh_cookies = switch;
        settings.general.auto_refresh_risk_accepted = accepted;
        self.engine.set_settings(settings).await.unwrap();
    }

    /// Lets the refresher look once and finish its round.
    async fn round(&self) {
        self.engine.start_refreshing();
        tokio::time::sleep(LOOK_EVERY + APART * 10).await;
    }

    /// Launches one account and returns how that ended.
    async fn launch(&self, at: usize) -> LaunchStage {
        let id = self.ids[at];
        let mut events = self.engine.events();
        self.engine.launch(vec![(id, place())]).unwrap();
        loop {
            if let Event::Launch { account, stage } = events.recv().await.unwrap()
                && account == id
                && stage.is_final()
            {
                return stage;
            }
        }
    }
}

fn faults_of_the_network() -> [ApiError; 4] {
    [
        ApiError::Network(NetworkFailure::Timeout),
        ApiError::Unexpected {
            status: 503,
            body: RedactedBody::new("", &[]),
        },
        ApiError::Malformed { what: "reply" },
        ApiError::NotFound,
    ]
}

// ---------------------------------------------------------------- states

#[tokio::test(start_paused = true)]
async fn a_network_fault_never_marks_an_account() {
    let rig = Rig::new(1).await;
    for error in faults_of_the_network() {
        let before = rig.account(0).state;
        rig.api.fail_next(error.clone());
        rig.engine.check_health(&rig.ids).await.unwrap();
        assert_eq!(rig.account(0).state, before, "check: {error:?}");

        rig.api.fail_next(error.clone());
        rig.launch(0).await;
        let after = rig.state(0);
        assert!(
            matches!(after, StateKind::Ok | StateKind::LaunchFailed),
            "launch: {error:?} gave {after:?}"
        );
    }
    let limited = ApiError::RateLimited { retry_after: None };
    rig.api.fail_next(limited);
    rig.engine.check_health(&rig.ids).await.unwrap();
    assert!(!rig.account(0).state.blocks_relaunch());
}

#[tokio::test]
async fn a_check_records_the_state_and_a_later_success_clears_it() {
    let rig = Rig::new(1).await;
    let id = rig.ids[0];
    let user = rig.api.users.lock().unwrap().remove(&cookie(1)).unwrap();
    let mut events = rig.engine.events();
    rig.engine.check_health(&rig.ids).await.unwrap();
    let account = rig.account(0);
    assert_eq!(account.state.kind, StateKind::Expired);
    assert_eq!(account.state.since, Some(NOW));
    assert_eq!(account.last_check.unwrap().at, NOW);
    let mut told = false;
    while let Ok(event) = events.try_recv() {
        told |= matches!(event, Event::AccountState { account, .. } if account == id);
    }
    assert!(told);

    rig.api.users.lock().unwrap().insert(cookie(1), user);
    rig.engine.check_health(&rig.ids).await.unwrap();
    assert_eq!(rig.state(0), StateKind::Ok);
}

#[tokio::test]
async fn a_new_sign_in_clears_the_state() {
    let rig = Rig::new(1).await;
    rig.set_state(0, StateKind::Expired).await;
    rig.engine
        .sign_in_again(rig.ids[0], cookie(1).into())
        .await
        .unwrap();
    assert_eq!(rig.state(0), StateKind::Ok);
}

#[tokio::test]
async fn expired_and_restricted_accounts_are_refused_and_the_rest_launch() {
    let rig = Rig::new(3).await;
    rig.set_state(0, StateKind::Expired).await;
    rig.set_state(1, StateKind::Moderated).await;
    let alone = rig.engine.launch(vec![(rig.ids[0], place())]);
    assert!(matches!(
        alone,
        Err(EngineError::Launch(LaunchError::AccountExpired))
    ));
    rig.engine
        .edit_account(rig.ids[1], |a| a.saved_target = Some(place()))
        .await
        .unwrap();
    assert!(matches!(
        rig.engine.launch_again(rig.ids[1]),
        Err(EngineError::Launch(LaunchError::AccountModerated))
    ));
    assert!(rig.api.calls().is_empty());

    let jobs = rig.ids.iter().map(|&id| (id, place())).collect();
    assert_eq!(rig.engine.launch(jobs).unwrap(), 1);
    let stages = rig.engine.launch_stages().unwrap();
    for refused in &rig.ids[..2] {
        assert!(matches!(stages[refused], LaunchStage::Failed { .. }));
    }
}

#[tokio::test]
async fn a_security_check_allows_a_launch_by_hand_which_clears_it() {
    let rig = Rig::new(1).await;
    rig.api
        .fail_next(ApiError::ChallengeRequired { kind: None });
    assert!(matches!(rig.launch(0).await, LaunchStage::Failed { .. }));
    let account = rig.account(0);
    assert_eq!(account.state.kind, StateKind::NeedsSecurityCheck);
    assert!(account.state.blocks_relaunch());

    let mut events = rig.engine.events();
    assert!(matches!(rig.launch(0).await, LaunchStage::Started { .. }));
    assert_eq!(rig.launcher.launched.lock().unwrap().len(), 1);
    // The state goes once the launch has been recorded.
    loop {
        if matches!(events.recv().await.unwrap(), Event::AccountState { .. }) {
            break;
        }
    }
    assert_eq!(rig.state(0), StateKind::Ok);
}

#[tokio::test]
async fn the_done_mark_is_only_the_users() {
    let rig = Rig::new(2).await;
    rig.set_state(1, StateKind::Expired).await;
    rig.engine.set_done(&rig.ids, true).await.unwrap();
    assert_eq!(rig.state(0), StateKind::Done);
    assert_eq!(rig.state(1), StateKind::Expired);
    rig.engine.check_health(&rig.ids[..1]).await.unwrap();
    assert_eq!(rig.state(0), StateKind::Done);
    assert!(rig.account(0).state.blocks_relaunch());
    rig.engine.set_done(&rig.ids, false).await.unwrap();
    assert_eq!(rig.state(0), StateKind::Ok);
    assert_eq!(rig.state(1), StateKind::Expired);
}

#[tokio::test]
async fn done_never_hides_a_state_that_needs_attention() {
    // The state before, and whether the mark is taken.
    let cases = [
        (StateKind::Ok, true),
        (StateKind::Done, true),
        (StateKind::Expired, false),
        (StateKind::Moderated, false),
        (StateKind::NeedsSecurityCheck, false),
        (StateKind::LaunchFailed, false),
    ];
    let rig = Rig::new(1).await;
    for (before, marked) in cases {
        rig.set_state(0, before).await;
        rig.engine.set_done(&rig.ids, true).await.unwrap();
        let expected = if marked { StateKind::Done } else { before };
        assert_eq!(rig.state(0), expected, "{before:?} done");
        rig.engine.set_done(&rig.ids, false).await.unwrap();
        let expected = if marked { StateKind::Ok } else { before };
        assert_eq!(rig.state(0), expected, "{before:?} undone");
    }
}

#[tokio::test]
async fn a_pasted_password_is_kept_only_when_passwords_are_saved() {
    let rig = Rig::new(1).await;
    let password = || Some(SecretString::from("FAKE:PASS"));
    let saved = || rig.engine.reveal_password(rig.ids[0]).unwrap();
    rig.engine
        .add_pasted(cookie(1).into(), password())
        .await
        .unwrap();
    assert!(saved().is_none());
    let mut settings = rig.engine.settings().unwrap();
    settings.general.save_passwords = true;
    rig.engine.set_settings(settings).await.unwrap();
    rig.engine
        .add_pasted(cookie(1).into(), password())
        .await
        .unwrap();
    assert_eq!(saved().unwrap().expose(), "FAKE:PASS");
}

// ----------------------------------------------------------- bulk checks

#[tokio::test]
async fn checks_run_three_at_a_time_and_report_progress() {
    let rig = Rig::new(8).await;
    let mut events = rig.engine.events();
    rig.engine.check_health(&rig.ids).await.unwrap();
    assert_eq!(rig.api.validating.lock().unwrap().1, 3);
    let mut progress = VecDeque::new();
    while let Ok(event) = events.try_recv() {
        if let Event::CheckProgress { done, total } = event {
            progress.push_back((done, total));
        }
    }
    assert!(progress.into_iter().eq((1..=8).map(|done| (done, 8))));
}

#[tokio::test(start_paused = true)]
async fn a_rate_limit_pauses_the_checks_and_they_finish() {
    for (asked, waited) in [(Some(10), 10), (None, 60), (Some(9_000), 9_000)] {
        let rig = Rig::new(5).await;
        rig.api.fail_next(ApiError::RateLimited {
            retry_after: asked.map(std::time::Duration::from_secs),
        });
        let start = Instant::now();
        rig.engine.check_health(&rig.ids).await.unwrap();
        assert_eq!(start.elapsed().as_secs(), waited);
        // The one that was limited is asked again.
        assert_eq!(rig.count("validate"), 6);
        assert!((0..5).all(|at| rig.account(at).last_check.is_some()));
    }
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_run_asks_about_no_more_accounts() {
    let rig = Rig::new(8).await;
    rig.api
        .fail_next(ApiError::RateLimited { retry_after: None });
    let (engine, ids) = (rig.engine.clone(), rig.ids.clone());
    let run = tokio::spawn(async move { engine.check_health(&ids).await });
    tokio::time::sleep(SECOND).await;
    rig.engine.cancel_checks();
    run.await.unwrap().unwrap();
    assert_eq!(rig.count("validate"), 3);
}

// -------------------------------------------------------------- renewing

#[tokio::test(start_paused = true)]
async fn renewing_needs_the_switch_and_the_accepted_notice() {
    for (switch, accepted) in [(false, false), (true, false), (false, true)] {
        let rig = Rig::new(1).await;
        rig.allow_refresh(switch, accepted).await;
        rig.round().await;
        assert_eq!(rig.count("sign_out_others"), 0, "{switch} {accepted}");
    }
    let rig = Rig::new(1).await;
    rig.allow_refresh(true, true).await;
    rig.round().await;
    assert_eq!(rig.count("sign_out_others"), 1);
    assert_eq!(rig.saved_cookie(0), "FAKE-COOKIE-1-rotated");
    assert_eq!(rig.account(0).last_refresh_attempt, Some(NOW));
}

#[tokio::test(start_paused = true)]
async fn the_attempt_is_on_disk_before_the_request_is_sent() {
    let rig = Rig::new(1).await;
    rig.allow_refresh(true, true).await;
    rig.vault.saves.lock().unwrap().clear();
    rig.round().await;
    let saves = rig.vault.saves.lock().unwrap();
    assert!(!saves[0].sent);
    assert_eq!(saves[0].attempts, [Some(NOW)]);
    assert_eq!(saves[0].cookies, [cookie(1)]);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_when_the_attempt_cannot_be_saved() {
    let rig = Rig::new(2).await;
    rig.allow_refresh(true, true).await;
    rig.vault.broken.store(true, Ordering::SeqCst);
    rig.round().await;
    assert_eq!(rig.count("sign_out_others"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_renewed_cookie_that_cannot_be_saved_is_kept_and_saved_later() {
    let rig = Rig::new(2).await;
    rig.allow_refresh(true, true).await;
    rig.vault.breaks_once_sent.store(true, Ordering::SeqCst);
    let mut events = rig.engine.events();
    rig.round().await;
    // The round stops: the next account is left for when saving works.
    assert_eq!(rig.count("sign_out_others"), 1);
    let held = rig.engine.reveal_cookie(rig.ids[0]).unwrap();
    assert_eq!(held.expose(), "FAKE-COOKIE-1-rotated");
    let mut warned = false;
    while let Ok(event) = events.try_recv() {
        warned |= matches!(
            event,
            Event::Notice {
                severity: Severity::Error,
                ..
            }
        );
    }
    assert!(warned);
    rig.vault.breaks_once_sent.store(false, Ordering::SeqCst);
    rig.engine.close().await.unwrap();
    assert_eq!(rig.saved_cookie(0), "FAKE-COOKIE-1-rotated");
}

#[tokio::test(start_paused = true)]
async fn closing_waits_for_a_renewal_and_ends_them() {
    let rig = Rig::new(1).await;
    rig.allow_refresh(true, true).await;
    rig.engine.start_refreshing();
    let renewing = rig.engine.signing.lock().await;
    let engine = rig.engine.clone();
    let closing = tokio::spawn(async move { engine.close().await });
    tokio::time::sleep(SECOND).await;
    assert!(!closing.is_finished());
    drop(renewing);
    closing.await.unwrap().unwrap();
    tokio::time::sleep(LOOK_EVERY * 2).await;
    assert_eq!(rig.count("sign_out_others"), 0);
}

#[tokio::test(start_paused = true)]
async fn an_account_with_a_client_or_a_locked_file_is_not_renewed() {
    let rig = Rig::new(1).await;
    rig.launch(0).await;
    // Recording the launch makes it recently used; take that back.
    tokio::time::sleep(SECOND).await;
    rig.engine
        .edit_account(rig.ids[0], |a| a.last_used = None)
        .await
        .unwrap();
    rig.allow_refresh(true, true).await;
    rig.round().await;
    assert_eq!(rig.count("sign_out_others"), 0);

    let locked = Engine::new(
        Store::new(Arc::new(MemoryVault::default())),
        rig.api.clone(),
        Arc::new(NoImporter),
    );
    locked.start_refreshing();
    tokio::time::sleep(LOOK_EVERY * 2).await;
    assert_eq!(rig.count("sign_out_others"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_lost_reply_keeps_the_old_cookie_and_is_not_repeated() {
    // Roblox did nothing, or did it and the answer never arrived.
    for applied in [false, true] {
        let rig = Rig::new(1).await;
        rig.allow_refresh(true, true).await;
        if applied {
            rig.api.users.lock().unwrap().clear();
        }
        rig.api
            .fail_next(ApiError::Network(NetworkFailure::Interrupted));
        rig.round().await;
        tokio::time::sleep(LOOK_EVERY * 3).await;
        assert_eq!(rig.count("sign_out_others"), 1);
        assert_eq!(rig.count("validate"), 1);
        assert_eq!(rig.saved_cookie(0), cookie(1));
        let expected = if applied {
            StateKind::Expired
        } else {
            StateKind::Ok
        };
        assert_eq!(rig.state(0), expected);
    }
}

#[tokio::test(start_paused = true)]
async fn only_old_healthy_accounts_that_did_not_opt_out_are_renewed() {
    let rig = Rig::new(5).await;
    let edit = |at: usize, change: fn(&mut Account)| rig.engine.edit_account(rig.ids[at], change);
    let recent = |a: &mut Account| a.last_used = Some(NOW - DUE_AFTER + time::Duration::DAY);
    edit(0, recent).await.unwrap();
    edit(1, |a| a.skip_auto_refresh = true).await.unwrap();
    edit(2, |a| a.state.kind = StateKind::Done).await.unwrap();
    let tried = |a: &mut Account| a.last_refresh_attempt = Some(NOW - time::Duration::DAY);
    edit(3, tried).await.unwrap();
    let old = |a: &mut Account| a.last_used = Some(NOW - DUE_AFTER - time::Duration::DAY);
    edit(4, old).await.unwrap();
    rig.allow_refresh(true, true).await;
    rig.round().await;
    assert_eq!(rig.count("sign_out_others"), 1);
    assert_eq!(rig.saved_cookie(4), "FAKE-COOKIE-5-rotated");
}

#[tokio::test(start_paused = true)]
async fn accounts_are_renewed_apart_and_a_rate_limit_stops_the_round() {
    let rig = Rig::new(3).await;
    rig.allow_refresh(true, true).await;
    rig.engine.start_refreshing();
    tokio::time::sleep(LOOK_EVERY + SECOND).await;
    assert_eq!(rig.count("sign_out_others"), 1);
    rig.api
        .fail_next(ApiError::RateLimited { retry_after: None });
    tokio::time::sleep(APART).await;
    assert_eq!(rig.count("sign_out_others"), 2);
    tokio::time::sleep(APART * 4).await;
    assert_eq!(rig.count("sign_out_others"), 2);
}

#[tokio::test(start_paused = true)]
async fn renewing_ends_with_the_engine() {
    let rig = Rig::new(1).await;
    rig.allow_refresh(true, true).await;
    rig.engine.start_refreshing();
    let task = rig.engine.refresher.get().unwrap().clone();
    let weak = Arc::downgrade(&rig.engine);
    drop(rig.engine);
    tokio::time::sleep(SECOND).await;
    assert!(weak.upgrade().is_none());
    assert!(task.is_finished());
}
