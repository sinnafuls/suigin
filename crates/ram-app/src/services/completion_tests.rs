use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const HOOK: &str = "https://hooks.example.com/done/FAKE-TOKEN";

fn to(server: &MockServer) -> Completion {
    Completion {
        // Never contacted: posts go to the mock server.
        answers: Some(vec!["93.184.215.14".parse().unwrap()]),
        test_origin: Some(Url::parse(&server.uri()).unwrap()),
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
