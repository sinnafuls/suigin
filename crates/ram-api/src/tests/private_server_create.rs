//! Creating a private server: free only, and asked for once.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::common::*;
use ram_core::account::UniverseId;
use ram_core::error::ApiError;
use ram_core::traits::GamesApi;
use serde_json::json;
use tokio::io::AsyncReadExt;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, ResponseTemplate};

const UNIVERSE: UniverseId = UniverseId(77);

#[tokio::test]
async fn the_price_sent_is_zero_after_the_csrf_token() {
    let (server, client, _) = start().await;
    Mock::given(method("POST"))
        .and(path("/v1/games/vip-servers/77"))
        .and(header("x-csrf-token", "FAKE-CSRF"))
        .and(body_json(json!({ "name": "Mine", "expectedPrice": 0 })))
        .respond_with(ok(json!({})))
        .expect(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(403).insert_header("x-csrf-token", "FAKE-CSRF"))
        .expect(1)
        .mount(&server)
        .await;
    client
        .create_private_server(&who(COOKIE), UNIVERSE, " Mine ")
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unknown_outcome_or_a_refusal_is_never_sent_again() {
    for reply in [
        ResponseTemplate::new(400),
        ResponseTemplate::new(429),
        ResponseTemplate::new(500),
        ResponseTemplate::new(503),
        ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(2)),
    ] {
        let server = wiremock::MockServer::start().await;
        let (client, _) = client_at(server.uri(), std::time::Duration::from_millis(300));
        let answered_in_time = reply.clone();
        Mock::given(method("POST"))
            .respond_with(answered_in_time)
            .expect(1)
            .mount(&server)
            .await;
        let made = client
            .create_private_server(&who(COOKIE), UNIVERSE, "Mine")
            .await;
        assert!(made.is_err(), "{made:?}");
    }
}

#[tokio::test]
async fn a_bad_name_sends_nothing() {
    let (server, client, _) = start().await;
    Mock::given(method("POST"))
        .respond_with(ok(json!({})))
        .expect(0)
        .mount(&server)
        .await;
    for name in ["", "   ", &"x".repeat(51)] {
        let refused = client
            .create_private_server(&who(COOKIE), UNIVERSE, name)
            .await;
        assert!(
            matches!(refused, Err(ApiError::InvalidInput(_))),
            "{name:?}"
        );
    }
}

#[tokio::test]
async fn a_connection_that_drops_after_the_request_is_not_tried_again() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(AtomicUsize::new(0));
    let count = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            // Read, then hang up without an answer.
            let _ = stream.read(&mut [0; 4096]).await;
        }
    });
    let (client, _) = client_at(address, std::time::Duration::from_secs(5));
    let made = client
        .create_private_server(&who(COOKIE), UNIVERSE, "Mine")
        .await;
    assert!(made.is_err());
    assert_eq!(seen.load(Ordering::SeqCst), 1);
}
