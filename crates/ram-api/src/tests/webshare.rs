//! The WebShare config call. Values are made up.

use std::time::Duration;

use ram_core::error::ApiError;
use ram_core::secret::SecretString;
use ram_core::traits::WebShareApi;
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::common::{client_at, on, requests};

const KEY: &str = "FAKE-WEBSHARE-KEY";
const CONFIG: &str = "/api/v2/proxy/config/";

#[tokio::test]
async fn a_config_is_read_with_the_token_header_and_lower_case_countries() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(CONFIG))
        .and(header("authorization", format!("Token {KEY}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "fakeuser",
            "password": "FAKE-PROXY-PASS",
            "available_countries": { "US": 40, "GB": 12, "usa": 1, "x1": 2 }
        })))
        .mount(&server)
        .await;
    let (client, _) = client_at(server.uri(), Duration::from_secs(20));
    let config = client.config(&SecretString::from(KEY)).await.unwrap();
    assert_eq!(config.username, "fakeuser");
    assert_eq!(config.password.expose(), "FAKE-PROXY-PASS");
    assert_eq!(config.countries, ["gb", "us"]);
    let sent = requests(&server).await;
    assert_eq!(
        sent[0]
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok()),
        Some("Token FAKE-WEBSHARE-KEY")
    );
    // The key is not sent anywhere else, and no cookie is involved.
    assert_eq!(sent.len(), 1);
    assert!(sent[0].headers.get("cookie").is_none());
}

#[tokio::test]
async fn a_refused_key_is_reported_without_quoting_it() {
    let server = MockServer::start().await;
    on(&server, "GET", CONFIG, ResponseTemplate::new(401)).await;
    let (client, _) = client_at(server.uri(), Duration::from_secs(20));
    let error = client.config(&SecretString::from(KEY)).await.unwrap_err();
    let shown = format!(
        "{error} {error:?} {}",
        ram_core::Explain::explain(&error).message
    );
    assert!(!shown.contains(KEY), "{shown}");
    assert!(matches!(error, ApiError::InvalidInput(_)), "{error:?}");
}

#[tokio::test]
async fn an_unexpected_shape_or_missing_password_is_malformed() {
    for body in [
        json!({ "username": "fakeuser" }),
        json!({ "username": "fake user", "password": "FAKE" }),
        json!({ "username": "fakeuser", "password": "FAKE", "available_countries": [] }),
        json!("not an object"),
    ] {
        let server = MockServer::start().await;
        on(
            &server,
            "GET",
            CONFIG,
            ResponseTemplate::new(200).set_body_json(body.clone()),
        )
        .await;
        let (client, _) = client_at(server.uri(), Duration::from_secs(20));
        let error = client.config(&SecretString::from(KEY)).await.unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(KEY), "{shown}");
        assert!(
            matches!(
                error,
                ApiError::Malformed { .. } | ApiError::InvalidInput(_)
            ),
            "{body}: {error:?}"
        );
    }
}

#[tokio::test]
async fn a_rate_limit_is_passed_on_and_a_too_large_reply_is_refused() {
    let limited = MockServer::start().await;
    on(&limited, "GET", CONFIG, ResponseTemplate::new(429)).await;
    let (client, _) = client_at(limited.uri(), Duration::from_secs(20));
    assert!(matches!(
        client.config(&SecretString::from(KEY)).await,
        Err(ApiError::RateLimited { .. })
    ));

    let huge = MockServer::start().await;
    let big = "x".repeat(70 * 1024);
    on(
        &huge,
        "GET",
        CONFIG,
        ResponseTemplate::new(200).set_body_json(json!({
            "username": "fakeuser",
            "password": big,
        })),
    )
    .await;
    let (client, _) = client_at(huge.uri(), Duration::from_secs(20));
    assert!(matches!(
        client.config(&SecretString::from(KEY)).await,
        Err(ApiError::Malformed { .. })
    ));
}
