//! Reading a ban out of a join reply.

use super::common::*;
use ram_core::PlaceId;
use ram_core::traits::GamesApi;
use serde_json::{Value, json};
use wiremock::Mock;
use wiremock::matchers::{body_json, method, path};

async fn read(reply: Value) -> Option<String> {
    let (server, client, _) = start().await;
    Mock::given(method("POST"))
        .and(path("/v1/join-game"))
        .and(body_json(json!({ "placeId": 5 })))
        .respond_with(ok(reply))
        .expect(1)
        .mount(&server)
        .await;
    client
        .experience_ban(&who(COOKIE), PlaceId(5))
        .await
        .unwrap()
}

#[tokio::test]
async fn only_a_named_ban_counts() {
    let table = [
        (json!({ "status": 2 }), None),
        (json!({ "statusData": null }), None),
        (
            json!({ "statusData": { "creatorExperienceBan": null } }),
            None,
        ),
        (
            json!({ "statusData": { "creatorExperienceBan": false } }),
            None,
        ),
        (json!({ "statusData": { "displayReason": "Full" } }), None),
        (
            json!({ "statusData": { "creatorExperienceBan": true } }),
            Some(""),
        ),
        (
            json!({ "statusData": { "creatorExperienceBan": { "displayReason": "a\nb" } } }),
            Some("ab"),
        ),
    ];
    for (reply, expected) in table {
        let shown = reply.to_string();
        assert_eq!(read(reply).await.as_deref(), expected, "{shown}");
    }
}
