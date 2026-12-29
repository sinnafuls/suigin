//! Arranging one group's windows, on demand and after a launch.

use super::*;
use ram_core::groups::{FitScreen, GroupConfig};
use ram_watch::layout::Spread;

/// The first account is in the group "Farm", which arranges as `config` says.
async fn farm(arrange: bool, fit: bool) -> Rig {
    let rig = Rig::new(true).await;
    let config = GroupConfig {
        group: "Farm".to_owned(),
        default_place: Some(PlaceId(5)),
        arrange_after_launch: arrange,
        fit: fit.then(FitScreen::default),
        ..GroupConfig::default()
    };
    rig.engine
        .edit_account(rig.first, |a| a.join("Farm"))
        .await
        .unwrap();
    rig.engine.save_group_config(config).await.unwrap();
    rig
}

async fn started(rig: &mut Rig, account: AccountId) -> ProcessKey {
    let LaunchStage::Started { process: Some(key) } = rig.outcome(account).await else {
        panic!("not started");
    };
    rig.put(key, CORNER);
    key
}

#[tokio::test]
async fn arranging_a_group_moves_only_the_clients_launched_from_it() {
    let mut rig = farm(false, false).await;
    // The second is a member too, but was launched on its own.
    let second = rig.second;
    rig.engine
        .set_members("Farm", &[second], true)
        .await
        .unwrap();
    let alone = rig.launch(second).await;
    rig.put(alone, CORNER);
    rig.engine.launch_group("Farm").unwrap();
    let first = rig.first;
    let grouped = started(&mut rig, first).await;
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(rig.at(grouped), CORNER, "off by default");

    rig.engine
        .arrange_group_windows("Farm", Spread::All)
        .await
        .unwrap();
    assert_ne!(rig.at(grouped), CORNER);
    assert_eq!(rig.at(alone), CORNER);

    rig.engine.arrange_windows(Spread::All).await.unwrap();
    assert_ne!(rig.at(alone), CORNER);
}

#[tokio::test]
async fn a_launched_group_is_arranged_once() {
    let mut rig = farm(true, false).await;
    let second = rig.second;
    let alone = rig.launch(second).await;
    rig.put(alone, CORNER);
    rig.engine.launch_group("Farm").unwrap();
    let first = rig.first;
    let grouped = started(&mut rig, first).await;
    rig.engine.scan(NOW).await.unwrap();
    assert_ne!(rig.at(grouped), CORNER);
    assert_eq!(rig.at(alone), CORNER);

    // Moved by the user: left there until the next launch.
    rig.put(grouped, CORNER);
    rig.engine.scan(minutes(1)).await.unwrap();
    assert_eq!(rig.at(grouped), CORNER);
}

#[tokio::test]
async fn fit_to_screen_wins_over_arranging() {
    let mut rig = farm(true, true).await;
    rig.engine.launch_group("Farm").unwrap();
    let first = rig.first;
    let grouped = started(&mut rig, first).await;
    rig.engine.scan(NOW).await.unwrap();
    let fitted = rig.at(grouped);
    assert_eq!(fitted.width, fitted.height, "not fitted");
}
