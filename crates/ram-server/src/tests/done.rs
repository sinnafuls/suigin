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

#[tokio::test]
async fn an_executor_reports_its_account_by_user_id_or_name() {
    let rig = Rig::new().await;
    rig.settings(&[ApiScope::EditAccounts], false).await;
    let path = "/v1/accounts/done";
    let account = rig.engine.accounts().unwrap()[0].clone();
    let by_id = format!(r#"{{"user_id":{}}}"#, account.user_id);
    let by_name = format!(r#"{{"username":"{}"}}"#, account.username.to_uppercase());
    // A second report changes nothing and answers the same.
    for body in [&by_id, &by_id, &by_name] {
        let answer = rig.call("POST", path, body).await;
        let expected = format!(r#"{{"account":"{}","done":true}}"#, account.id);
        assert_eq!((answer.status, answer.body), (200, expected), "{body}");
    }
    let state = rig.engine.accounts().unwrap()[0].state.kind;
    assert_eq!(state, StateKind::Done);
    for (body, status) in [
        (r#"{"user_id":999}"#, 404),
        (r#"{"username":"nobody"}"#, 404),
        (r#"{"user_id":0}"#, 400),
        ("{}", 400),
        (r#"{"user_id":1,"username":"fake_one"}"#, 400),
    ] {
        assert_eq!(rig.call("POST", path, body).await.status, status, "{body}");
    }
    // Two accounts under one name, as an import can leave them.
    let second = rig.engine.accounts().unwrap()[1].id;
    let name = account.username.clone();
    rig.engine
        .edit_account(second, |a| a.username = name)
        .await
        .unwrap();
    assert_eq!(rig.call("POST", path, &by_name).await.status, 400);
    assert_eq!(rig.call("GET", path, "").await.status, 405);
    let ask = Ask {
        method: "POST",
        path,
        body: &by_id,
    };
    assert_eq!(rig.send(&ask, "").await.status, 401);
    rig.settings(&[ApiScope::Launch], false).await;
    assert_eq!(rig.call("POST", path, &by_id).await.status, 403);
}

#[tokio::test]
async fn a_report_that_rotates_needs_the_launch_permission() {
    let rig = Rig::new().await;
    let account = rig.engine.accounts().unwrap()[0].clone();
    let body = format!(r#"{{"user_id":{}}}"#, account.user_id);
    let mut config = rig
        .engine
        .grouping()
        .unwrap()
        .config_or_default(&account.group);
    // The group the account is listed under, then another it is in.
    let mut other = rig.engine.grouping().unwrap().config_or_default(GROUP);
    for (listed, second) in [(true, false), (false, true)] {
        config.rotation.enabled = listed;
        rig.engine.save_group_config(config.clone()).await.unwrap();
        other.rotation.enabled = second;
        rig.engine.save_group_config(other.clone()).await.unwrap();
        rig.settings(&[ApiScope::EditAccounts], false).await;
        let refused = rig.call("POST", "/v1/accounts/done", &body).await;
        assert_eq!(refused.status, 403, "{listed} {second}");
        let state = rig.engine.accounts().unwrap()[0].state.kind;
        assert_eq!(state, StateKind::Ok);
    }
    rig.settings(&[ApiScope::EditAccounts, ApiScope::Launch], false)
        .await;
    let answer = rig.call("POST", "/v1/accounts/done", &body).await;
    assert_eq!(answer.status, 200);
}
