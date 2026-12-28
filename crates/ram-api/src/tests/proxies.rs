//! Session checks through a proxy. A mock server plays the proxy: the address
//! asked for does not exist, so an answer can only have come through it.

use std::time::Duration;

use ram_core::error::{ApiError, NetworkFailure};
use ram_core::secret::SecretString;
use ram_core::traits::AuthApi;
use serde_json::json;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::common::client_at;

const NOWHERE: &str = "http://roblox.invalid";
/// Nothing listens on port 1.
const DEAD: &str = "http://FAKE-USER:FAKE-PASS@127.0.0.1:1";

fn hop(url: &str) -> Option<SecretString> {
    Some(SecretString::from(url))
}

async fn proxy(reply: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any()).respond_with(reply).mount(&server).await;
    server
}

fn user() -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"id": 1, "name": "fake", "displayName": "Fake"}))
}

async fn asked(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[tokio::test]
async fn a_dead_or_refusing_proxy_is_passed_over() {
    let refusing = proxy(ResponseTemplate::new(407)).await;
    let good = proxy(user().insert_header(
        "set-cookie",
        ".ROBLOSECURITY=FAKE-NEW; domain=.roblox.com; path=/",
    ))
    .await;
    let (client, _sink) = client_at(NOWHERE.to_owned(), Duration::from_secs(20));
    let route = [hop(DEAD), hop(&refusing.uri()), hop(&good.uri())];
    let via = client.validate_via(&"FAKE-OLD".into(), &route).await;
    assert_eq!(via.failed, [0, 1]);
    let login = via.answer.unwrap();
    // A replaced cookie is kept the same way as without a proxy.
    assert_eq!(login.cookie.expose(), "FAKE-NEW");
    assert_eq!(asked(&good).await, 1);
}

#[tokio::test]
async fn with_no_proxy_left_nothing_else_is_tried() {
    let (client, _) = client_at(NOWHERE.to_owned(), Duration::from_secs(20));
    let route = [hop(DEAD), hop("not an address")];
    let via = client.validate_via(&"FAKE-COOKIE".into(), &route).await;
    assert_eq!(via.failed, [0, 1]);
    let error = via.answer.unwrap_err();
    assert_eq!(error, ApiError::Network(NetworkFailure::Connect));
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("FAKE"), "{shown}");
}

#[tokio::test]
async fn an_answer_from_roblox_ends_the_route() {
    let limited = proxy(ResponseTemplate::new(429).insert_header("retry-after", "7")).await;
    let second = proxy(user()).await;
    let (client, _) = client_at(NOWHERE.to_owned(), Duration::from_secs(20));
    let route = [hop(&limited.uri()), hop(&second.uri())];
    let via = client.validate_via(&"FAKE-COOKIE".into(), &route).await;
    assert!(via.failed.is_empty());
    let answer = via.answer.unwrap_err();
    assert!(
        matches!(answer, ApiError::RateLimited { retry_after: Some(d) } if d == Duration::from_secs(7)),
        "{answer:?}"
    );
    assert_eq!(asked(&second).await, 0);
}

#[tokio::test]
async fn other_requests_do_not_use_a_proxy() {
    let server = proxy(user()).await;
    let through = proxy(user()).await;
    let (client, _) = client_at(server.uri(), Duration::from_secs(20));
    let via = client
        .validate_via(&"FAKE-COOKIE".into(), &[hop(&through.uri())])
        .await;
    via.answer.unwrap();
    client.validate(&"FAKE-COOKIE".into()).await.unwrap();
    assert_eq!((asked(&through).await, asked(&server).await), (1, 1));
}
