//! A group's frame-rate cap, which its accounts without one of their own take.

use super::*;
use ram_core::groups::GroupConfig;

async fn farm(rig: &Rig, fps: Option<u16>) {
    for id in [rig.first, rig.second] {
        rig.engine
            .edit_account(id, |a| a.group = "Farm".into())
            .await
            .unwrap();
    }
    let config = GroupConfig {
        group: "Farm".to_owned(),
        default_place: Some(PlaceId(1234)),
        fps_cap: fps,
        ..GroupConfig::default()
    };
    rig.engine.save_group_config(config).await.unwrap();
}

/// The frame-rate cap each launched account asked for, by account.
fn caps(rig: &Rig) -> Vec<(AccountId, Option<u16>)> {
    let launched = rig.launcher.launched.lock().unwrap().clone();
    let caps = rig.launcher.caps.lock().unwrap().clone();
    launched.into_iter().map(|(id, _)| id).zip(caps).collect()
}

#[tokio::test]
async fn a_groups_cap_applies_to_accounts_with_none_of_their_own() {
    let mut rig = Rig::new(true).await;
    farm(&rig, Some(30)).await;
    rig.engine
        .edit_account(rig.first, |a| a.fps_cap = Some(60))
        .await
        .unwrap();
    rig.engine.launch_group("Farm").unwrap();
    rig.outcome(rig.first).await;
    rig.outcome(rig.second).await;
    let caps = caps(&rig);
    assert_eq!(caps.len(), 2);
    let cap = |id: AccountId| caps.iter().find(|(a, _)| *a == id).unwrap().1;
    assert_eq!(cap(rig.first), Some(60), "its own wins");
    assert_eq!(cap(rig.second), Some(30), "the group's");
}

#[tokio::test]
async fn without_a_group_cap_nothing_is_asked() {
    let mut rig = Rig::new(true).await;
    farm(&rig, None).await;
    rig.engine.launch_group("Farm").unwrap();
    rig.outcome(rig.first).await;
    rig.outcome(rig.second).await;
    assert!(caps(&rig).iter().all(|(_, cap)| cap.is_none()));
}

#[tokio::test]
async fn a_cap_outside_five_to_two_forty_is_refused() {
    let rig = Rig::new(true).await;
    farm(&rig, None).await;
    for bad in [Some(4), Some(241), Some(0)] {
        let mut config = rig.engine.grouping().unwrap().config_or_default("Farm");
        config.fps_cap = bad;
        assert!(
            rig.engine.save_group_config(config).await.is_err(),
            "{bad:?}"
        );
    }
    for good in [5, 240] {
        let mut config = rig.engine.grouping().unwrap().config_or_default("Farm");
        config.fps_cap = Some(good);
        rig.engine.save_group_config(config).await.unwrap();
    }
}
