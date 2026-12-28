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
