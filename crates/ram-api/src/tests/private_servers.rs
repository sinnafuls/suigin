//! Renewing the join code of a private server.

use super::common::*;
use ram_core::traits::GamesApi;
use serde_json::json;
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, ResponseTemplate};

#[tokio::test]
async fn a_new_join_code_is_asked_for_and_returned() {
    let (server, client, _) = start().await;
    Mock::given(method("PATCH"))
        .and(path("/v1/vip-servers/42"))
        .and(body_json(json!({ "newJoinCode": true })))
        .respond_with(ok(json!({ "joinCode": "FAKE-CODE", "link": "FAKE-LINK" })))
        .expect(1)
        .mount(&server)
        .await;
    let new = client.renew_join_code(&who(COOKIE), 42).await.unwrap();
    assert_eq!(new.unwrap().expose(), "FAKE-LINK");
}

#[tokio::test]
async fn a_server_error_is_not_retried() {
    let (server, client, _) = start().await;
    Mock::given(method("PATCH"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    assert!(client.renew_join_code(&who(COOKIE), 42).await.is_err());
}
