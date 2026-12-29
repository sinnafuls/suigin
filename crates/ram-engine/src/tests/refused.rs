//! Refused cookies: the restriction notice and "Add anyway".

use ram_core::moderation::Moderation;
use ram_core::{AccountState, ApiError, StateKind, UserId};

use super::*;

fn restricted(reason: &str) -> Moderation {
    Moderation {
        reason: Some(reason.to_owned()),
        ..Moderation::default()
    }
}

#[tokio::test]
async fn a_check_keeps_the_last_reason_until_the_account_works_again() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    let account = || rig.engine.accounts().unwrap().remove(0);
    *rig.api.notice.lock().unwrap() = restricted("Spam");

    rig.api.fail_next(ApiError::Moderated);
    rig.engine.check_health(&[id]).await.unwrap();
    assert_eq!(account().state.kind, StateKind::Moderated);
    let kept = account().moderation.unwrap();
    assert_eq!(kept.reason.as_deref(), Some("Spam"));
    assert_eq!(kept.banned, Some(false));

    // Roblox says nothing the next time: the reason stays.
    *rig.api.notice.lock().unwrap() = Moderation::default();
    rig.api.fail_next(ApiError::Moderated);
    rig.engine.check_health(&[id]).await.unwrap();
    assert_eq!(
        account().moderation.unwrap().reason.as_deref(),
        Some("Spam")
    );

    rig.engine.check_health(&[id]).await.unwrap();
    assert_eq!(account().state, AccountState::default());
    assert_eq!(account().moderation, None);
}

#[tokio::test]
async fn an_expired_cookie_is_not_sent_again_for_a_reason() {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    rig.api.fail_next(ApiError::SessionExpired);
    rig.engine.check_health(&[id]).await.unwrap();
    assert!(!rig.api.calls().contains(&"moderation"));
}

#[tokio::test]
async fn a_refused_cookie_does_not_go_direct_beside_proxies() {
    let rig = Rig::new().await;
    let mut settings = rig.engine.settings().unwrap();
    settings.proxies.enabled = true;
    settings.proxies.notice_accepted = true;
    rig.engine.set_settings(settings).await.unwrap();
    let cookie: SecretString = "FAKE-COOKIE-9".into();
    let looked = rig
        .engine
        .look_up_refused(&cookie, StateKind::Moderated, "fake_two");
    looked.await.unwrap();
    assert!(!rig.api.calls().contains(&"moderation"));
}

#[tokio::test]
async fn a_refused_cookie_is_stored_only_when_added_and_never_twice() {
    let rig = Rig::new().await;
    let cookie: SecretString = "FAKE-COOKIE-9".into();
    let user = rig.api.users.lock().unwrap()["FAKE-COOKIE-2"].clone();
    rig.api.public_bans.lock().unwrap().insert(user.id.0);
    *rig.api.notice.lock().unwrap() = restricted("Spam");

    let engine = &rig.engine;
    let found = engine
        .look_up_refused(&cookie, StateKind::Moderated, "fake_two")
        .await
        .unwrap();
    assert_eq!(found.moderation.banned, Some(true));
    assert!(!format!("{found:?}").contains("FAKE-COOKIE"));
    assert_eq!(engine.accounts().unwrap(), []);

    let id = engine
        .add_refused(found.clone(), cookie.clone(), None)
        .await
        .unwrap();
    let account = engine.accounts().unwrap().remove(0);
    assert_eq!(account.user_id, UserId(2));
    assert_eq!(account.state.kind, StateKind::Moderated);
    assert!(account.state.blocks_launch());
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-9"));

    let again = engine
        .add_refused(found, "FAKE-COOKIE-8".into(), None)
        .await
        .unwrap_err();
    assert!(!format!("{again} {again:?}").contains("FAKE-COOKIE"));
    let looked = engine.look_up_refused(&cookie, StateKind::Expired, "fake_two");
    assert!(looked.await.is_err());
    assert_eq!(engine.accounts().unwrap().len(), 1);
    assert_eq!(rig.saved_cookie(id).as_deref(), Some("FAKE-COOKIE-9"));
}
