use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const HOOK: &str = "https://hooks.example.com/done/FAKE-TOKEN";

fn to(server: &MockServer) -> Completion {
    Completion {
        // Never contacted: posts go to the mock server.
        answers: Some(vec!["93.184.215.14".parse().unwrap()]),
        test_origin: Some(Url::parse(&server.uri()).unwrap()),
        limit: None,
    }
}

async fn answering(codes: &[u16]) -> MockServer {
    let server = MockServer::start().await;
    for &code in codes {
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(code).insert_header("location", "/elsewhere"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    server
}

#[tokio::test]
async fn a_server_error_is_retried_once_and_nothing_else_is() {
    let cases: [(&[u16], bool, usize); 5] = [
        (&[204], true, 1),
        (&[500, 204], true, 2),
        (&[503, 502, 204], false, 2),
        (&[404, 204], false, 1),
        (&[307, 204], false, 1),
    ];
    for (codes, sent, requests) in cases {
        let server = answering(codes).await;
        let body = r#"{"event":"test"}"#;
        assert_eq!(
            to(&server).send(&HOOK.into(), body).await,
            sent,
            "{codes:?}"
        );
        let got = server.received_requests().await.unwrap();
        assert_eq!(got.len(), requests, "{codes:?}");
        assert_eq!(got[0].body, body.as_bytes());
    }
}

#[tokio::test]
async fn http_and_local_addresses_are_never_posted_to() {
    let server = answering(&[204]).await;
    for address in [
        "http://hooks.example.com/done",
        "https://user:pw@hooks.example.com/done",
        "https://127.0.0.1/done",
        "https://2130706433/done",
        "https://10.0.0.5/done",
        "https://192.168.1.1/done",
        "https://172.16.0.1/done",
        "https://169.254.169.254/latest",
        "https://100.64.0.1/done",
        "https://0.0.0.0/done",
        "https://[::1]/done",
        "https://[fe80::1]/done",
        "https://[fd00::1]/done",
        "https://[::ffff:127.0.0.1]/done",
        "https://[2002:7f00:1::]/done",
        "not an address",
    ] {
        assert!(!to(&server).send(&address.into(), "{}").await, "{address}");
    }
    // A public name that leads home, alone or beside a public address.
    for answers in [
        vec!["127.0.0.1"],
        vec!["93.184.215.14", "192.168.0.2"],
        vec!["::1"],
        vec![],
    ] {
        let mut hook = to(&server);
        hook.answers = Some(answers.iter().map(|a| a.parse().unwrap()).collect());
        assert!(!hook.send(&HOOK.into(), "{}").await, "{answers:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_name_localhost_is_refused_by_what_it_resolves_to() {
    let hook = Completion::default();
    assert!(!hook.send(&"https://localhost:1/done".into(), "{}").await);
    assert!(hook.checked("https://localhost/done").await.is_none());
}

#[tokio::test]
async fn the_solver_is_sent_the_body_and_retried_once() {
    let body = SecretString::from(r#"{"username":"fake_one","cookie":"FAKE-COOKIE-1"}"#);
    let token = SecretString::from("FAKE-SOLVER-TOKEN");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"status":"ok"}"#))
        .mount(&server)
        .await;
    let reply = to(&server).solve(&HOOK.into(), Some(&token), &body).await;
    assert_eq!(reply.as_deref(), Some(r#"{"status":"ok"}"#));
    let got = server.received_requests().await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].body, body.expose().as_bytes());
    assert_eq!(got[1].headers["authorization"], "Bearer FAKE-SOLVER-TOKEN");
    assert!(
        got[1].headers["user-agent"]
            .to_str()
            .unwrap()
            .starts_with("suigin/")
    );
}

#[tokio::test]
async fn a_solver_refusal_or_a_long_reply_gives_nothing() {
    for (code, text) in [(403, String::new()), (200, "a".repeat(MOST_REPLY + 1))] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(code).set_body_string(text))
            .mount(&server)
            .await;
        let reply = to(&server).solve(&HOOK.into(), None, &"{}".into()).await;
        assert_eq!(reply, None, "{code}");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn the_cookie_is_never_sent_to_http_or_local_addresses() {
    let server = answering(&[200]).await;
    let body = SecretString::from("FAKE-COOKIE-1");
    for address in [
        "http://solver.example.com/solve",
        "https://127.0.0.1/solve",
        "https://192.168.1.1/solve",
        "https://169.254.1.1/solve",
        "https://[::1]/solve",
    ] {
        assert_eq!(
            to(&server).solve(&address.into(), None, &body).await,
            None,
            "{address}"
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_solver_that_takes_too_long_is_given_up_without_a_retry() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let completion = Completion {
        limit: Some(Duration::from_millis(200)),
        ..to(&server)
    };
    let reply = completion.solve(&HOOK.into(), None, &"{}".into()).await;
    assert_eq!(reply, None);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}
