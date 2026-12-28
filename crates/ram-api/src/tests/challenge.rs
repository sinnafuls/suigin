//! The challenge calls, against made-up replies in the assumed shapes.

use ram_core::challenge::{ChallengePass, ContinueResult, TicketReply};
use ram_core::error::ApiError;
use ram_core::traits::{AuthApi, ChallengeApi};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::common::*;

const PUZZLE: &str = "/proof-of-work-service/v1/pow-puzzle";
const CONTINUE: &str = "/challenge/v1/continue";
const SESSION: &str = "FAKE-SESSION";

fn challenged() -> ResponseTemplate {
    ResponseTemplate::new(403)
        .append_header("rblx-challenge-id", "FAKE-ID")
        .append_header("rblx-challenge-type", "proofofwork")
        .append_header("rblx-challenge-metadata", "FAKE-METADATA")
}

async fn on(server: &MockServer, verb: &str, at: &str, reply: ResponseTemplate) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(reply)
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_challenged_ticket_keeps_what_the_challenge_said() {
    let (server, client, _) = start().await;
    on(&server, "GET", "/v1/client-assertion/", challenged()).await;
    let who = who(COOKIE);
    let TicketReply::Challenge(found) = client.ticket_or_challenge(&who, None).await.unwrap()
    else {
        panic!("not a challenge");
    };
    assert_eq!(found.kind, "proofofwork");
    assert_eq!(found.id.expose(), "FAKE-ID");
    assert_eq!(found.metadata.expose(), "FAKE-METADATA");
    assert!(!format!("{found:?}").contains("FAKE-"));
    // Without solving it stays the plain error, after the same one request.
    let kind = Some("proofofwork".to_owned());
    assert_eq!(
        client.auth_ticket(&who).await.unwrap_err(),
        ApiError::ChallengeRequired { kind }
    );
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_passed_challenge_goes_with_the_ticket_request() {
    let (server, client, _) = start().await;
    let assertion = json!({ "clientAssertion": "FAKE-ASSERTION" });
    let ok = ResponseTemplate::new(200).set_body_json(assertion);
    on(&server, "GET", "/v1/client-assertion/", ok).await;
    let ticket = ResponseTemplate::new(200).append_header("rbx-authentication-ticket", "FAKE-T");
    on(&server, "POST", "/v1/authentication-ticket/", ticket).await;
    let pass = ChallengePass {
        id: "FAKE-ID".into(),
        kind: "proofofwork".to_owned(),
        metadata: "FAKE-METADATA".into(),
    };
    let reply = client.ticket_or_challenge(&who(COOKIE), Some(&pass)).await;
    assert!(matches!(reply, Ok(TicketReply::Ticket(t)) if t.expose() == "FAKE-T"));
    for request in server.received_requests().await.unwrap() {
        assert_eq!(request.headers["rblx-challenge-id"], "FAKE-ID");
        assert_eq!(request.headers["rblx-challenge-type"], "proofofwork");
        assert_eq!(request.headers["rblx-challenge-metadata"], "FAKE-METADATA");
    }
}

#[tokio::test]
async fn the_puzzle_is_read_as_text_or_object() {
    for artifacts in [
        json!(r#"{"A":2,"N":"253","T":3}"#),
        json!({ "A": 2, "N": "253", "T": 3 }),
    ] {
        let (server, client, _) = start().await;
        let body = json!({ "puzzleType": "1", "artifacts": artifacts });
        let reply = ResponseTemplate::new(200).set_body_json(body);
        on(&server, "GET", PUZZLE, reply).await;
        let found = client
            .pow_puzzle(&who(COOKIE), &SESSION.into())
            .await
            .unwrap();
        assert_eq!(found.puzzle_type, "1");
        assert_eq!(found.artifacts, r#"{"A":2,"N":"253","T":3}"#);
        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent[0].url.query(), Some("sessionID=FAKE-SESSION"));
    }
}

#[tokio::test]
async fn only_an_accepted_answer_gives_a_token() {
    for (correct, token) in [(true, Some("FAKE-TOKEN")), (false, None)] {
        let (server, client, _) = start().await;
        let body =
            json!({ "answerCorrect": correct, "redemptionToken": "FAKE-TOKEN", "message": "" });
        let reply = ResponseTemplate::new(200).set_body_json(body);
        on(&server, "POST", PUZZLE, reply).await;
        let got = client
            .pow_answer(&who(COOKIE), &SESSION.into(), "3")
            .await
            .unwrap();
        assert_eq!(got.as_ref().map(|t| t.expose().as_str()), token);
        let sent = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&sent[0].body).unwrap();
        assert_eq!(body, json!({ "sessionID": SESSION, "solution": "3" }));
    }
}

#[tokio::test]
async fn continuing_ends_or_asks_for_more() {
    for (next, expected) in [("", None), ("captcha", Some("captcha"))] {
        let (server, client, _) = start().await;
        let body = json!({
            "challengeId": "FAKE-NEXT", "challengeType": next, "challengeMetadata": "{}"
        });
        let reply = ResponseTemplate::new(200).set_body_json(body);
        on(&server, "POST", CONTINUE, reply).await;
        let got = client
            .continue_challenge(&who(COOKIE), &"FAKE-ID".into(), "proofofwork", &"{}".into())
            .await
            .unwrap();
        match (got, expected) {
            (ContinueResult::Done, None) => {}
            (ContinueResult::Next(more), Some(kind)) => {
                assert_eq!(more.kind, kind);
                assert_eq!(more.metadata.expose(), "e30=");
            }
            (got, _) => panic!("{next}: {got:?}"),
        }
    }
}

#[tokio::test]
async fn refusals_of_the_challenge_calls_are_one_request_and_say_nothing_secret() {
    let cases = [
        (403, ResponseTemplate::new(403).set_body_string(SESSION)),
        (429, ResponseTemplate::new(429)),
        (500, ResponseTemplate::new(500).set_body_string(SESSION)),
        (403, challenged()),
        (200, ResponseTemplate::new(200).set_body_string(SESSION)),
    ];
    for (code, reply) in cases {
        let (server, client, _) = start().await;
        on(&server, "GET", PUZZLE, reply).await;
        let error = client
            .pow_puzzle(&who(COOKIE), &SESSION.into())
            .await
            .unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(SESSION), "{code}: {shown}");
        assert!(!shown.contains(COOKIE), "{code}: {shown}");
        assert_eq!(server.received_requests().await.unwrap().len(), 1, "{code}");
    }
}
