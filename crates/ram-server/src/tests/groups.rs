//! Listing and launching groups.

use ram_core::settings::ApiScope;

use super::*;

#[tokio::test]
async fn groups_are_listed_with_their_members_and_nothing_private() {
    let rig = Rig::new().await;
    rig.settings(&[ApiScope::ReadAccounts], true).await;
    let second = rig.engine.accounts().unwrap()[1].id;
    let listed = rig.call("GET", "/v1/groups", "").await;
    assert_eq!(
        listed.json(),
        serde_json::json!({ "groups": [
            { "name": "Default", "accounts": [rig.first, second] },
            { "name": GROUP, "accounts": [rig.first] },
        ]})
    );
    for secret in ["FAKE-LINK", "FAKE-ACCESS"] {
        assert!(!listed.body.contains(secret), "{}", listed.body);
    }
    let one = rig
        .call("GET", &format!("/v1/accounts/{}", rig.first), "")
        .await
        .json();
    assert_eq!(one["group"], "Default");
    assert_eq!(one["groups"], serde_json::json!(["Default", GROUP]));
    // The old routes filter by membership and keep their shape.
    let path = "/GetAccounts?Group=Fake%20group";
    assert_eq!(rig.call("GET", path, "").await.body, "fake_one");
    let rows = rig
        .call("GET", "/GetAccountsJson?Group=Fake%20group", "")
        .await
        .json();
    assert_eq!(rows[0]["Group"], "Default");
}

#[tokio::test]
async fn a_group_is_launched_by_name_with_the_launch_scope() {
    let rig = Rig::new().await;
    let path = "/v1/groups/launch";
    let body = format!(r#"{{"group":"{GROUP}"}}"#);
    rig.settings(&[ApiScope::ReadAccounts], false).await;
    let refused = rig.call("POST", path, &body).await;
    assert_eq!(refused.status, 403);
    assert!(refused.body.contains("launch"), "{}", refused.body);
    assert!(rig.launcher.launched.lock().unwrap().is_empty());

    rig.settings(&[ApiScope::Launch], false).await;
    for unknown in [r#"{"group":"nobody"}"#, r#"{"group":"fake group"}"#] {
        let answer = rig.call("POST", path, unknown).await;
        assert_eq!(answer.status, 404, "{unknown}");
        assert_eq!(answer.json()["error"]["code"], "no_such_group");
    }
    for bad in ["{}", r#"{"group":"Default","extra":1}"#, ""] {
        assert_eq!(rig.call("POST", path, bad).await.status, 400, "{bad}");
    }
    assert_eq!(rig.call("GET", path, "").await.status, 405);
    let answer = rig.call("POST", path, &body).await;
    assert_eq!(
        (answer.status, answer.body.as_str()),
        (200, r#"{"queued":1}"#)
    );
}
