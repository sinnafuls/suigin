//! What an account's state does to relaunching.

use ram_core::StateKind;

use super::*;

#[tokio::test]
async fn a_held_account_is_not_relaunched_even_once_the_state_is_gone() {
    for held in [
        StateKind::Expired,
        StateKind::Moderated,
        StateKind::NeedsSecurityCheck,
        StateKind::Done,
    ] {
        let mut rig = Rig::new(false).await;
        rig.relaunch_policy(rig.first, 5).await;
        let process = rig.launch(rig.first).await;
        rig.engine.scan(NOW).await.unwrap();
        rig.engine
            .edit_account(rig.first, |a| a.state.kind = held)
            .await
            .unwrap();
        rig.kill(process);
        for minute in 1..10 {
            rig.engine.scan(minutes(minute)).await.unwrap();
        }
        rig.engine
            .edit_account(rig.first, |a| a.state.kind = StateKind::Ok)
            .await
            .unwrap();
        for minute in 10..20 {
            rig.engine.scan(minutes(minute)).await.unwrap();
        }
        tokio::task::yield_now().await;
        assert_eq!(rig.launches(), 1, "{held:?}");
        assert!(rig.engine.relaunches().unwrap().is_empty(), "{held:?}");
    }
}
