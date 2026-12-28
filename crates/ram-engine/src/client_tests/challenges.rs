//! Which checks are answered, and that everything else stops and asks.

use ram_core::StateKind;
use ram_core::challenge::{Challenge, ContinueResult};

use super::*;
use crate::{CaptchaSecret, Notifier};

/// `{"sessionId":"FAKE-SESSION"}`
const METADATA: &str = "eyJzZXNzaW9uSWQiOiJGQUtFLVNFU1NJT04ifQ==";
const SOLVER: &str = "https://solver.example.com/solve";

/// Every call that answers a check.
const ANSWERING: [&str; 4] = [
    "ticket_or_challenge",
    "pow_puzzle",
    "pow_answer",
    "continue_challenge",
];

#[derive(Default)]
struct Outside {
    reply: Mutex<Option<String>>,
    solved: Mutex<Vec<String>>,
    reports: Mutex<Vec<String>>,
}

#[async_trait]
impl Notifier for Outside {
    fn toast(&self, _: &str, _: &str) {}
    async fn webhook(&self, _: &SecretString, _: &str) -> bool {
        true
    }
    async fn completion(&self, _: &SecretString, body: &str) -> bool {
        self.reports.lock().unwrap().push(body.to_owned());
        false
    }
    async fn solve(
        &self,
        _: &SecretString,
        _: Option<&SecretString>,
        body: &SecretString,
    ) -> Option<String> {
        self.solved.lock().unwrap().push(body.expose().clone());
        self.reply.lock().unwrap().clone()
    }
}

fn challenge(kind: &str) -> Challenge {
    Challenge {
        id: "FAKE-ID".into(),
        kind: kind.to_owned(),
        metadata: METADATA.into(),
    }
}

/// A rig with a saved solver, set up as `on` says.
async fn rig(enabled: bool, third_party: bool) -> (Rig, Arc<Outside>) {
    let rig = Rig::new(false).await;
    let outside = Arc::new(Outside::default());
    rig.engine.notify_with(outside.clone());
    let mut settings = rig.engine.settings().unwrap();
    settings.captcha.enabled = enabled;
    settings.captcha.notice_accepted = enabled;
    settings.captcha.third_party = third_party;
    settings.captcha.third_party_notice_accepted = third_party;
    rig.engine.set_settings(settings).await.unwrap();
    rig.engine
        .set_captcha_secret(CaptchaSecret::SolverAddress, Some(SOLVER.into()))
        .await
        .unwrap();
    (rig, outside)
}

fn meet(rig: &Rig, kinds: &[&str]) {
    let mut queued = rig.api.challenges.lock().unwrap();
    queued.extend(kinds.iter().map(|kind| challenge(kind)));
}

async fn run(rig: &mut Rig) -> LaunchStage {
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    let first = rig.first;
    rig.outcome(first).await
}

fn count(rig: &Rig, name: &str) -> usize {
    rig.api.calls().iter().filter(|c| **c == name).count()
}

fn state(rig: &Rig) -> StateKind {
    let accounts = rig.engine.accounts().unwrap();
    accounts
        .iter()
        .find(|a| a.id == rig.first)
        .unwrap()
        .state
        .kind
}

fn stopped(rig: &Rig, stage: &LaunchStage) {
    assert!(matches!(stage, LaunchStage::Failed { .. }), "{stage:?}");
    assert_eq!(state(rig), StateKind::NeedsSecurityCheck);
    assert_eq!(rig.launches(), 0);
}

#[tokio::test]
async fn with_solving_off_nothing_is_answered_or_sent() {
    for kind in ["proofofwork", "captcha"] {
        let (mut rig, outside) = rig(false, true).await;
        meet(&rig, &[kind]);
        let stage = run(&mut rig).await;
        stopped(&rig, &stage);
        for name in ANSWERING {
            assert_eq!(count(&rig, name), 0, "{name}");
        }
        assert!(outside.solved.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_puzzle_is_answered_and_the_launch_goes_on() {
    let (mut rig, outside) = rig(true, false).await;
    meet(&rig, &["proofofwork"]);
    let stage = run(&mut rig).await;
    assert!(matches!(stage, LaunchStage::Started { .. }), "{stage:?}");
    assert_eq!(state(&rig), StateKind::Ok);
    assert_eq!(count(&rig, "ticket_or_challenge"), 2);
    assert_eq!(count(&rig, "continue_challenge"), 1);
    assert!(outside.solved.lock().unwrap().is_empty());
}

#[tokio::test]
async fn what_cannot_be_answered_stops_without_going_on() {
    for kind in ["proofofspace", "twostepverification", "", "captcha"] {
        let (mut rig, outside) = rig(true, false).await;
        meet(&rig, &[kind]);
        let stage = run(&mut rig).await;
        stopped(&rig, &stage);
        assert_eq!(count(&rig, "ticket_or_challenge"), 1, "{kind}");
        for name in &ANSWERING[1..] {
            assert_eq!(count(&rig, name), 0, "{kind} {name}");
        }
        assert!(outside.solved.lock().unwrap().is_empty(), "{kind}");
    }
}

#[tokio::test]
async fn a_puzzle_followed_by_a_captcha_stops_without_a_solver() {
    let (mut rig, _) = rig(true, false).await;
    meet(&rig, &["proofofwork"]);
    let next = ContinueResult::Next(challenge("captcha"));
    rig.api.continued.lock().unwrap().push_back(next);
    let stage = run(&mut rig).await;
    stopped(&rig, &stage);
    assert_eq!(count(&rig, "ticket_or_challenge"), 1);
}

#[tokio::test]
async fn a_check_that_keeps_coming_back_is_given_up() {
    for (most, answered) in [(0, 0), (2, 2), (1000, 5)] {
        let (mut rig, _) = rig(true, false).await;
        let mut settings = rig.engine.settings().unwrap();
        settings.captcha.max_calls = most;
        rig.engine.set_settings(settings).await.unwrap();
        meet(&rig, &["proofofwork"; 8]);
        let stage = run(&mut rig).await;
        stopped(&rig, &stage);
        assert_eq!(count(&rig, "pow_puzzle"), answered, "{most}");
    }
}

#[tokio::test]
async fn only_a_solved_or_absent_captcha_lets_the_launch_go_on() {
    for (reply, goes_on) in [
        (Some(r#"{"status":"success"}"#), true),
        (Some(r#"{"status":"nocaptcha"}"#), true),
        (Some(r#"{"status":"limit"}"#), false),
        (Some(r#"{"status":"failed"}"#), false),
        (Some("FAKE-GARBAGE"), false),
        (None, false),
    ] {
        let (mut rig, outside) = rig(true, true).await;
        *outside.reply.lock().unwrap() = reply.map(str::to_owned);
        meet(&rig, &["captcha"]);
        let stage = run(&mut rig).await;
        if goes_on {
            assert!(matches!(stage, LaunchStage::Started { .. }), "{reply:?}");
        } else {
            stopped(&rig, &stage);
        }
        let sent = outside.solved.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let body: serde_json::Value = serde_json::from_str(&sent[0]).unwrap();
        assert_eq!(body["username"], "fake_one");
        assert_eq!(body["cookie"], "FAKE-COOKIE-1");
        assert_eq!(body["captcha_only"], true);
        assert_eq!(body["pow_only"], false);
    }
}

#[tokio::test]
async fn reports_hold_no_cookie_and_a_failed_one_changes_nothing() {
    let (mut rig, outside) = rig(true, false).await;
    let address = "https://reports.example.com/status";
    rig.engine
        .set_captcha_secret(CaptchaSecret::ReportAddress, Some(address.into()))
        .await
        .unwrap();
    meet(&rig, &["proofofwork"]);
    let stage = run(&mut rig).await;
    assert!(matches!(stage, LaunchStage::Started { .. }), "{stage:?}");
    for _ in 0..100 {
        if outside.reports.lock().unwrap().len() == 2 {
            break;
        }
        tokio::task::yield_now().await;
    }
    let reports = outside.reports.lock().unwrap().clone();
    let told: Vec<serde_json::Value> = reports
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect();
    assert_eq!(told.len(), 2, "{reports:?}");
    assert_eq!(told[0]["status"], "captcha");
    assert_eq!(told[0]["captcha_type"], "proofofwork");
    assert_eq!(told[1]["status"], "solved");
    assert!(told[1]["captcha_type"].is_null());
    assert!(!reports.concat().contains("FAKE-COOKIE"));
}

#[tokio::test]
async fn an_address_that_is_not_https_is_not_saved() {
    let (rig, _) = rig(true, true).await;
    for which in [CaptchaSecret::SolverAddress, CaptchaSecret::ReportAddress] {
        let saved = rig
            .engine
            .set_captcha_secret(which, Some("http://example.com/x".into()))
            .await;
        assert!(saved.is_err(), "{which:?}");
    }
}
