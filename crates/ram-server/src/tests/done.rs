//! Marking an account as done.

use ram_core::{AccountId, StateKind};

use super::*;

#[tokio::test]
async fn an_account_is_marked_done_and_back() {
    let rig = Rig::new().await;
    rig.settings(&[ApiScope::EditAccounts], false).await;
    let path = format!("/v1/accounts/{}/done", rig.first);
    for (body, state) in [
        (r#"{"done":true}"#, StateKind::Done),
        (r#"{"done":false}"#, StateKind::Ok),
    ] {
        let answer = rig.call("POST", &path, body).await;
        assert_eq!((answer.status, answer.body.as_str()), (200, "{}"));
        assert_eq!(rig.engine.accounts().unwrap()[0].state.kind, state);
    }
    assert_eq!(rig.call("POST", &path, "{}").await.status, 400);
    let unknown = format!("/v1/accounts/{}/done", AccountId::random());
    let answer = rig.call("POST", &unknown, r#"{"done":true}"#).await;
    assert_eq!(answer.status, 404);
}

#[tokio::test]
async fn a_mark_that_can_act_on_clients_needs_the_launch_permission() {
    let rig = Rig::new().await;
    let path = format!("/v1/accounts/{}/done", rig.first);
    let group = rig.engine.accounts().unwrap()[0].group.clone();
    for (switch, removal) in [(true, false), (false, true), (true, true)] {
        rig.engine
            .set_group_switch(&group, switch, 1)
            .await
            .unwrap();
        let mut settings = rig.engine.settings().unwrap();
        settings.general.remove_finished = removal;
        rig.engine.set_settings(settings).await.unwrap();
        for body in [r#"{"done":true}"#, r#"{"done":false}"#] {
            rig.settings(&[ApiScope::EditAccounts], false).await;
            let refused = rig.call("POST", &path, body).await;
            assert_eq!(refused.status, 403, "{switch} {removal}");
            let state = rig.engine.accounts().unwrap()[0].state.kind;
            assert_eq!(state, StateKind::Ok, "{switch} {removal}");
        }
        rig.settings(&[ApiScope::EditAccounts, ApiScope::Launch], false)
            .await;
        for body in [r#"{"done":true}"#, r#"{"done":false}"#] {
            assert_eq!(rig.call("POST", &path, body).await.status, 200);
        }
    }
    // Launch alone still does not edit.
    rig.settings(&[ApiScope::Launch], false).await;
    let refused = rig.call("POST", &path, r#"{"done":true}"#).await;
    assert_eq!(refused.status, 403);
}
