//! Group-level rejoin rules.

use super::*;
use ram_core::groups::GroupConfig;
use ram_core::traits::Vault;

async fn group_rejoin(rig: &Rig) {
    if !rig.engine.groups().unwrap().contains(&"Farm".to_owned()) {
        rig.engine.create_group("Farm").await.unwrap();
    }
    let config = GroupConfig {
        group: "Farm".to_owned(),
        relaunch: RelaunchPolicy {
            enabled: true,
            max_attempts: 2,
            ..RelaunchPolicy::default()
        },
        ..GroupConfig::default()
    };
    rig.engine.save_group_config(config).await.unwrap();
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

const REFUSED: &str = "[FLog::Warning] WebLogin HTTP error, statusCode: 429";
const QUITTING: &str = "[FLog::Warning] WebLogin authentication is failed and App is quitting";
const SHUT_DOWN: &str = "[FLog::SingleSurfaceApp] shutDown: (stage:None).";

/// Roblox answers "too many sign-ins", and the client closes itself in the
/// ordinary way. That looked like the user closing it.
#[tokio::test]
async fn a_refused_sign_in_is_rejoined_and_slows_the_queue() {
    let mut rig = Rig::new(false).await;
    group_rejoin(&rig).await;
    rig.engine
        .edit_account(rig.first, |a| a.group = "Farm".to_owned())
        .await
        .unwrap();
    let process = rig.launch(rig.first).await;
    rig.log(&[REFUSED, QUITTING, SHUT_DOWN]);
    rig.engine.scan(NOW).await.unwrap();
    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    assert!(matches!(
        rig.engine.relaunches().unwrap()[..],
        [(id, RelaunchStatus::Waiting { attempt: 1, .. })] if id == rig.first
    ));
    let told = rig.notices();
    let refused = told.iter().filter(|m| m.contains("refused a sign-in"));
    assert_eq!(refused.count(), 1, "{told:?}");
    rig.engine.scan(minutes(2)).await.unwrap();
    let queued = rig.engine.launch_stages().unwrap();
    assert!(!queued[&rig.first].is_final(), "{queued:?}");
}

/// The app was closed and opened again while the client ran, and the client's
/// log never said where it was.
#[tokio::test]
async fn a_client_from_before_a_restart_of_the_app_is_rejoined_where_it_was() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 3).await;
    rig.engine
        .edit_account(rig.first, |a| a.last_target = Some(place(1234)))
        .await
        .unwrap();
    watching::found_running(&rig).await;
    rig.engine.scan(NOW).await.unwrap();
    let process = rig.engine.instances().unwrap()[0].process;
    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(minutes(5)).await.unwrap();
    rig.outcome(rig.first).await;
    assert_eq!(*rig.launcher.targets.lock().unwrap(), [place(1234)]);
}

/// A launch is remembered with the account, for the next start of the app.
#[tokio::test]
async fn a_launch_remembers_where_it_went() {
    let mut rig = Rig::new(false).await;
    rig.launch(rig.first).await;
    let account = &rig.engine.accounts().unwrap()[0];
    assert_eq!(account.last_target, Some(place(1234)));
    assert_eq!(account.playing_in, None);
}

/// An account in two groups uses the rules of the one it was launched from.
#[tokio::test]
async fn the_group_it_was_launched_from_decides() {
    let mut rig = Rig::new(false).await;
    group_rejoin(&rig).await;
    rig.engine.create_group("Calm").await.unwrap();
    for group in ["Farm", "Calm"] {
        rig.engine
            .set_members(group, &[rig.first], true)
            .await
            .unwrap();
        let mut config = rig.engine.grouping().unwrap().config_or_default(group);
        config.default_place = Some(PlaceId(5));
        rig.engine.save_group_config(config).await.unwrap();
    }
    for (group, rejoins) in [("Calm", false), ("Farm", true)] {
        rig.engine.launch_group(group).unwrap();
        let LaunchStage::Started {
            process: Some(process),
        } = rig.outcome(rig.first).await
        else {
            panic!("not started");
        };
        rig.engine.scan(NOW).await.unwrap();
        rig.kill(process);
        rig.engine.scan(NOW).await.unwrap();
        assert_eq!(
            !rig.engine.relaunches().unwrap().is_empty(),
            rejoins,
            "{group}"
        );
    }
}

/// With a single attempt allowed, a refusal still leaves it. The long run is
/// tested with the relaunch tracker.
#[tokio::test]
async fn a_refused_sign_in_does_not_use_up_an_attempt() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 1).await;
    let process = rig.launch(rig.first).await;
    rig.log(&[REFUSED, QUITTING, SHUT_DOWN]);
    rig.engine.scan(NOW).await.unwrap();
    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    assert!(matches!(
        rig.engine.relaunches().unwrap()[..],
        [(
            _,
            RelaunchStatus::Waiting {
                attempt: 1,
                limit: 1,
                ..
            }
        )]
    ));
}

/// A late save from a screen that still shows the old name.
#[tokio::test]
async fn a_renamed_group_does_not_come_back_and_its_clients_follow() {
    let mut rig = Rig::new(false).await;
    group_rejoin(&rig).await;
    rig.engine
        .set_members("Farm", &[rig.first], true)
        .await
        .unwrap();
    let mut config = rig.engine.grouping().unwrap().config_or_default("Farm");
    config.default_place = Some(PlaceId(5));
    rig.engine.save_group_config(config.clone()).await.unwrap();
    rig.engine.launch_group("Farm").unwrap();
    rig.outcome(rig.first).await;
    rig.engine.rename_group("Farm", "Alts").await.unwrap();
    assert!(matches!(
        rig.engine.save_group_config(config).await,
        Err(EngineError::NoSuchGroup)
    ));
    assert_eq!(rig.engine.groups().unwrap(), ["Alts", "Default"]);
    let process = rig.processes.running.lock().unwrap()[0].key;
    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(minutes(5)).await.unwrap();
    rig.outcome(rig.first).await;
    let account = &rig.engine.accounts().unwrap()[0];
    assert_eq!(account.playing_in.as_deref(), Some("Alts"));
}

/// Windows took the launch, but no client came of it.
#[tokio::test]
async fn a_launch_that_never_shows_a_client_is_tried_again() {
    let mut rig = Rig::new(false).await;
    rig.relaunch_policy(rig.first, 3).await;
    rig.launcher.lost.store(true, Ordering::SeqCst);
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    rig.outcome(rig.first).await;
    rig.watch(0, 270).await;
    assert_eq!(rig.launches(), 1);
    assert!(rig.engine.relaunches().unwrap().is_empty());
    rig.launcher.lost.store(false, Ordering::SeqCst);
    rig.watch(300, 450).await;
    rig.outcome(rig.first).await;
    assert_eq!(rig.launches(), 2);
}

/// The file from before the update stays as a backup, even if nothing else is
/// saved.
#[tokio::test]
async fn converted_data_is_written_at_once_over_a_backup() {
    let vault = Arc::new(MemoryVault::default());
    let old = VaultData {
        converted: true,
        ..VaultData::default()
    };
    vault.save(&old, &VaultKey::WindowsUser).unwrap();
    let store = Store::new(vault.clone());
    store.unlock(VaultKey::WindowsUser).await.unwrap();
    assert_eq!(vault.backups().unwrap().len(), 1);
    store.save().await.unwrap();
    assert_eq!(vault.backups().unwrap().len(), 1, "saved twice");
}
