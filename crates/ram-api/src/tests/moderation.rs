//! The restriction notice and the public ban flag.

use ram_core::account::UserId;
use ram_core::error::ApiError;
use ram_core::moderation::Moderation;
use ram_core::traits::{AuthApi, UsersApi};
use serde_json::json;
use time::macros::datetime;

use super::common::*;

const V2: &str = "/v2/not-approved";
const V1: &str = "/v1/not-approved";

#[tokio::test]
async fn a_notice_is_read_and_bounded() {
    let (server, client, _) = start().await;
    let notice = json!({
        "punishmentTypeDescription": "Banned 7 Days",
        "messageToUser": "Spam\u{7}\nagain",
        "endDate": "2030-01-02T03:04:05.123Z",
    });
    on(&server, "GET", V2, ok(notice)).await;
    let said = client.moderation(&who(COOKIE)).await.unwrap();
    assert_eq!(said.reason.as_deref(), Some("Banned 7 Days: Spam again"));
    let until = datetime!(2030-01-02 03:04:05.123 UTC);
    assert_eq!(said.until, Some(until));
    let sent = requests(&server).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(header(&sent[0], "x-bound-auth-token"), None);
    assert!(header(&sent[0], "referer").is_some());
}

#[tokio::test]
async fn an_unknown_shape_says_nothing_and_both_versions_are_asked() {
    let (server, client, _) = start().await;
    on(&server, "GET", V2, ok(json!({ "surprise": 1 }))).await;
    on(&server, "GET", V1, ok(json!([1, 2]))).await;
    let said = client.moderation(&who(COOKIE)).await.unwrap();
    assert_eq!(said, Moderation::default());
    assert_eq!(requests(&server).await.len(), 2);
}

#[tokio::test]
async fn a_failure_is_an_error_without_the_cookie() {
    let (server, client, _) = start().await;
    let echo = reply(500, json!({ "errors": [{ "message": COOKIE }] }));
    on(&server, "GET", V2, echo.clone()).await;
    on(&server, "GET", V1, echo).await;
    let error = client.moderation(&who(COOKIE)).await.unwrap_err();
    assert!(!format!("{error} {error:?}").contains(COOKIE));
}

#[tokio::test]
async fn a_rate_limit_stops_after_one_request() {
    let (server, client, _) = start().await;
    on(&server, "GET", V2, reply(429, json!({}))).await;
    assert!(matches!(
        client.moderation(&who(COOKIE)).await,
        Err(ApiError::RateLimited { .. })
    ));
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn banned_users_are_found_and_the_flag_is_read() {
    let (server, client, _) = start().await;
    let found = ok(json!({ "data": [user_json(5, "builder")] }));
    on(&server, "POST", "/v1/usernames/users", found).await;
    on(
        &server,
        "GET",
        "/v1/users/5",
        ok(json!({ "isBanned": true })),
    )
    .await;
    on(&server, "GET", "/v1/users/6", ok(json!({ "id": 6 }))).await;

    client.find_user("builder").await.unwrap();
    let sent = body(&requests(&server).await[0]);
    assert_eq!(sent["excludeBannedUsers"], json!(false));
    assert_eq!(client.is_banned(UserId(5)).await.unwrap(), Some(true));
    assert_eq!(client.is_banned(UserId(6)).await.unwrap(), None);
    assert!(
        requests(&server)
            .await
            .iter()
            .all(|r| header(r, "cookie").is_none())
    );
}
