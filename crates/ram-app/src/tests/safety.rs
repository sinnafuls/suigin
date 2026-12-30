//! Quick Log In, the clipboard, presence and the log: what must not go wrong.

use std::sync::atomic::AtomicU32;
use std::time::Instant;

use ram_api::{Endpoints, RobloxClient};
use ram_core::secret::RedactedBody;
use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::clipboard::{CLEAR_AFTER, CLEAR_TRIES, RETRY_EVERY};
use crate::quick_login::LONGEST_PAUSE;

const ENTER: &str = "/auth-token-service/v1/login/enterCode";
const VALIDATE: &str = "/auth-token-service/v1/login/validateCode";
const CREATE: &str = "/auth-token-service/v1/login/create";
const STATUS: &str = "/auth-token-service/v1/login/status";
const CANCEL: &str = "/auth-token-service/v1/login/cancel";
const LOGIN: &str = "/v2/login";

/// The app with the real Roblox client, pointed at a server on this PC.
fn served(rig: &mut Rig, server: &MockServer) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let engine = {
        let _inside = runtime.enter();
        let store = Store::new(rig.vault.clone());
        let api = RobloxClient::new(Endpoints::all_at(server.uri()), store.clone()).unwrap();
        Engine::new(store, Arc::new(api), Arc::new(FakeImporter))
    };
    let platform = Platform {
        clipboard: Box::new(|| None),
        pick_file: Arc::new(|| None),
        pick_script_file: Arc::new(|| None),
        pick_cookie_file: Arc::new(|| None),
        browser: None,
        copy_secret: Arc::new(|_: &str| true),
        clear_secret: Arc::new(|_: &str| true),
        show_folder: Arc::new(|| {}),
    };
    *rig.app() = App::new(engine, runtime.handle().clone(), platform);
    rig.runtime = runtime;
    rig.wait(|app| matches!(app.phase, Phase::Open) && !app.accounts.is_empty());
}

fn replies(rig: &Rig, server: &MockServer, at: &str, reply: ResponseTemplate) {
    let mock = Mock::given(path(at)).respond_with(reply);
    rig.runtime.block_on(mock.mount(server));
}

fn requests(rig: &Rig, server: &MockServer, at: &str) -> usize {
    let all = rig.runtime.block_on(server.received_requests()).unwrap();
    all.iter().filter(|r| r.url.path() == at).count()
}

fn until(rig: &mut Rig, done: impl Fn(&mut Rig) -> bool) {
    let started = Instant::now();
    while !done(rig) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "never happened"
        );
        rig.turn();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Looks a code up and lets Roblox answer `device`.
fn confirm_step(device: &Value) -> (Rig, MockServer) {
    let mut rig = Rig::new();
    let server = rig.runtime.block_on(MockServer::start());
    served(&mut rig, &server);
    let ok = ResponseTemplate::new(200).set_body_json(device);
    replies(&rig, &server, ENTER, ok);
    rig.quick_login("");
    rig.type_code("FAKE12");
    rig.click("Look up code");
    rig.settle();
    rig.past_the_pause();
    (rig, server)
}

#[test]
fn a_device_roblox_says_nothing_about_cannot_be_approved() {
    let (mut rig, server) = confirm_step(&json!({}));
    assert!(rig.shows("cannot be approved here"));
    assert!(rig.shows("get a new code on your device"));
    rig.click("Approve");
    rig.app().approve();
    rig.settle();
    assert!(matches!(rig.step_of_quick_login(), Step::Confirm(_)));
    assert_eq!(requests(&rig, &server, VALIDATE), 0);
}

#[test]
fn one_missing_detail_is_said_and_still_approvable() {
    let (mut rig, server) = confirm_step(&json!({ "location": "Nowhere" }));
    replies(&rig, &server, VALIDATE, ResponseTemplate::new(200));
    assert!(rig.shows("Roblox did not say"));
    assert!(rig.shows("Nowhere"));
    rig.click("Approve");
    rig.settle();
    assert!(matches!(rig.step_of_quick_login(), Step::Approved));
    assert_eq!(requests(&rig, &server, VALIDATE), 1);
}

#[test]
fn approve_waits_a_moment_and_the_device_stays_while_approving() {
    let mut rig = Rig::new();
    rig.quick_login("FAKE12");
    rig.click("Look up code");
    for _ in 0..100 {
        if matches!(rig.step_of_quick_login(), Step::Confirm(_)) {
            break;
        }
        rig.turn();
    }
    // The second click of a double click on "Look up code".
    rig.harness.step();
    rig.harness.get_by_label("Approve").click();
    rig.harness.step();
    assert!(matches!(rig.step_of_quick_login(), Step::Confirm(_)));

    rig.past_the_pause();
    rig.harness.get_by_label("Approve").click();
    rig.harness.step();
    rig.harness.step();
    // The answer is not in yet.
    assert!(matches!(rig.step_of_quick_login(), Step::Approving(_)));
    assert!(rig.shows("Fake device"));
    assert!(rig.shows("Nowhere"));
    rig.settle();
    assert_eq!(rig.count("approve"), 1);
}

#[test]
fn closing_while_the_approval_is_on_its_way_adds_nothing() {
    let mut rig = Rig::new();
    let server = rig.runtime.block_on(MockServer::start());
    served(&mut rig, &server);
    let offer = json!({ "code": "FAKE12", "privateKey": "FAKE-KEY" });
    let offer = ResponseTemplate::new(200).set_body_json(offer);
    replies(&rig, &server, CREATE, offer);
    let validated = ResponseTemplate::new(200)
        .set_body_json(json!({ "status": "Validated" }))
        .set_delay(Duration::from_millis(500));
    replies(&rig, &server, STATUS, validated);
    replies(&rig, &server, CANCEL, ResponseTemplate::new(200));

    rig.app().open_add_account();
    rig.wait(waiting_for_code);
    // Skip the pause before the first check.
    rig.runtime.block_on(async {
        tokio::time::pause();
        tokio::time::advance(POLL_EVERY).await;
        tokio::time::resume();
    });
    until(&mut rig, |rig| requests(rig, &server, STATUS) == 1);
    rig.app().dialog = None;

    until(&mut rig, |rig| {
        requests(rig, &server, CANCEL) + requests(rig, &server, LOGIN) > 0
    });
    assert_eq!(requests(&rig, &server, LOGIN), 0);
    assert_eq!(requests(&rig, &server, CANCEL), 1);
    assert_eq!(rig.app().accounts.len(), 4);
}

#[test]
fn an_absurd_retry_after_does_not_stop_the_polling() {
    let mut rig = Rig::new();
    start_add(&mut rig, &[]);
    rig.api.fail_next(ApiError::RateLimited {
        retry_after: Some(Duration::MAX),
    });
    rig.advance(POLL_EVERY);
    assert_eq!(rig.count("poll_offer"), 1);
    rig.advance(LONGEST_PAUSE);
    assert_eq!(rig.count("poll_offer"), 2);
}

// ------------------------------------------------------------- clipboard

/// A clipboard another program holds for the first `refusals` attempts.
fn held_clipboard(rig: &mut Rig, refusals: u32) -> Arc<AtomicU32> {
    let tries = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&tries);
    rig.app().platform.clear_secret =
        Arc::new(move |_: &str| count.fetch_add(1, Ordering::SeqCst) >= refusals);
    rig.app().hold_secret("FAKE-SECRET".into());
    tries
}

const NOT_CLEARED: &str = "could not be cleared";

#[test]
fn clearing_the_clipboard_is_tried_again() {
    let mut rig = Rig::new();
    let tries = held_clipboard(&mut rig, 2);
    rig.turn();
    rig.advance(CLEAR_AFTER);
    for _ in 0..CLEAR_TRIES {
        rig.advance(RETRY_EVERY);
    }
    assert_eq!(tries.load(Ordering::SeqCst), 3);
    assert!(!rig.shows(NOT_CLEARED));
}

#[test]
fn a_clipboard_that_stays_held_is_not_called_cleared() {
    let mut rig = Rig::new();
    let tries = held_clipboard(&mut rig, u32::MAX);
    rig.turn();
    rig.advance(CLEAR_AFTER);
    for _ in 0..CLEAR_TRIES {
        rig.advance(RETRY_EVERY);
    }
    assert_eq!(tries.load(Ordering::SeqCst), CLEAR_TRIES);
    assert!(rig.shows(NOT_CLEARED));
}

#[test]
fn the_quick_log_in_code_is_copied_as_a_secret() {
    let mut rig = Rig::new();
    start_add(&mut rig, &[]);
    rig.click("Copy");
    // The timer starts once the background has run.
    rig.turn();
    assert_eq!(*rig.clipboard.lock().unwrap(), "FAKE12");
    rig.advance(CLEAR_AFTER);
    assert_eq!(*rig.clipboard.lock().unwrap(), "");
}

// ------------------------------------------------------ presence and log

fn show_presence(rig: &mut Rig, every: Duration) {
    let engine = Arc::clone(&rig.app().engine);
    let mut settings = engine.settings().unwrap();
    settings.general.show_presence = true;
    settings.general.presence_interval = every;
    rig.runtime.block_on(engine.set_settings(settings)).unwrap();
    rig.wait(|app| app.settings.general.show_presence);
}

#[test]
fn a_refused_presence_request_is_reported() {
    let mut rig = Rig::new();
    rig.api.fail_next(ApiError::Unexpected {
        status: 503,
        body: RedactedBody::new("", &[]),
    });
    show_presence(&mut rig, Duration::from_secs(60));
    rig.turn();
    assert_eq!(rig.count("presence"), 1);
    assert!(rig.shows("503"));
}

#[test]
fn presence_is_asked_for_at_the_chosen_interval() {
    let mut rig = Rig::new();
    show_presence(&mut rig, Duration::from_secs(90));
    assert_eq!(rig.count("presence"), 1);
    rig.advance(Duration::from_secs(89));
    assert_eq!(rig.count("presence"), 1);
    rig.advance(Duration::from_secs(1));
    assert_eq!(rig.count("presence"), 2);
}

#[test]
fn a_log_that_cannot_be_written_is_said_once() {
    let mut rig = Rig::new();
    rig.app().tell_log_problem(None);
    assert!(rig.app().notices.is_empty());
    for _ in 0..2 {
        rig.app().tell_log_problem(Some("access denied"));
    }
    rig.turn();
    assert_eq!(rig.app().notices.len(), 1);
    assert!(rig.shows("cannot write its log file: access denied"));
}

#[test]
fn remove_is_in_line_with_launch() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    let visible = rig.app().visible();
    rig.app().selection.click(id, false, false, &visible);
    rig.turn();
    rig.turn();
    let middle = |rig: &Rig, label: &str| rig.harness.get_by_label(label).rect().center().y;
    let launch = middle(&rig, "Launch");
    assert!((middle(&rig, "Remove") - launch).abs() < 1.0);

    // Unsaved changes add a row above and move nothing.
    rig.app().draft.as_mut().unwrap().now.alias.push('x');
    rig.turn();
    rig.turn();
    assert!((middle(&rig, "Remove") - launch).abs() < 1.0);
    let save = middle(&rig, "Save (Ctrl+S)");
    assert!((launch - save - theme::LAUNCH_BAR).abs() < 1.0);
}

#[test]
fn a_long_sign_in_state_stays_inside_the_side_panel() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    let state = ram_core::AccountState {
        kind: ram_core::StateKind::LaunchFailed,
        reason: "FAKE reason".to_owned(),
        since: Some(time::OffsetDateTime::now_utc() - time::Duration::minutes(59)),
    };
    rig.app().on_account_state(id, state);
    let visible = rig.app().visible();
    rig.app().selection.click(id, false, false, &visible);
    rig.turn();
    rig.turn();
    let check = rig.harness.get_by_label("Check").rect();
    assert!(check.right() <= 1100.0 - 16.0 + 0.5, "{check:?}");
}
