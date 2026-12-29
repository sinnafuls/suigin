//! A protected account's sign-in is not renewed by itself.

use super::*;

#[tokio::test(start_paused = true)]
async fn a_protected_account_is_not_renewed() {
    let rig = Rig::new(2).await;
    rig.engine
        .edit_account(rig.ids[0], |a| a.protected = true)
        .await
        .unwrap();
    rig.allow_refresh(true, true).await;
    rig.round().await;
    assert_eq!(rig.count("sign_out_others"), 1);
    assert_eq!(rig.saved_cookie(0), cookie(1));
    assert_eq!(rig.saved_cookie(1), "FAKE-COOKIE-2-rotated");
}
