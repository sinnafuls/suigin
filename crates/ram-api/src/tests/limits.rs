//! Replies far larger than Roblox sends.

use ram_core::error::ApiError;
use ram_core::traits::AuthApi;
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use super::common::*;

#[tokio::test]
async fn an_enormous_reply_is_refused() {
    let (server, client, _) = start().await;
    let body = format!(
        r#"{{"id":1,"name":"a","displayName":"a","pad":"{}"}}"#,
        "x".repeat(17 * 1024 * 1024)
    );
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .expect(1)
        .mount(&server)
        .await;

    let result = client.validate(&COOKIE.into()).await;

    assert!(matches!(result, Err(ApiError::Malformed { what: "reply" })));
}
