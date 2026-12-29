//! Group-level rejoin rules.

use super::*;
use ram_core::groups::GroupConfig;

async fn group_rejoin(rig: &Rig) {
    let mut config = GroupConfig {
        group: "Farm".to_owned(),
        relaunch: RelaunchPolicy {
            enabled: true,
            max_attempts: 2,
            ..RelaunchPolicy::default()
        },
        ..GroupConfig::default()
    };
    rig.engine.save_group_config(config.clone()).await.unwrap();
    let _ = &mut config;
}

#[tokio::test]
async fn the_group_rule_rejoins_a_crashed_client() {
    let mut rig = Rig::new(false).await;
    rig.engine
        .edit_account(rig.first, |a| a.group = "Farm".to_owned())
        .await
        .unwrap();
    group_rejoin(&rig).await;
    let process = rig.launch(rig.first).await;
    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(minutes(5)).await.unwrap();
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Started { .. }
    ));
    assert_eq!(rig.launches(), 2);
}

#[tokio::test]
async fn an_account_can_opt_out_of_its_groups_rejoin() {
    let mut rig = Rig::new(false).await;
    rig.engine
        .edit_account(rig.first, |a| {
            a.group = "Farm".to_owned();
            a.follow_group_relaunch = false;
        })
        .await
        .unwrap();
    group_rejoin(&rig).await;
    let process = rig.launch(rig.first).await;
    rig.kill(process);
    for minute in 0..5 {
        rig.engine.scan(minutes(minute)).await.unwrap();
    }
    assert_eq!(rig.launches(), 1);
}
