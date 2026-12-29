//! Server pools, launching a group, and replacing finished accounts.

use ram_core::groups::{GroupConfig, GroupRotation, JoinMode, PoolServer, ServerPool};
use ram_core::{PrivateCode, StateKind, UserId};

use super::*;

const SPOT: WindowRect = WindowRect {
    x: 40,
    y: 30,
    width: 640,
    height: 520,
};

async fn add(rig: &Rig, number: u64) -> AccountId {
    let cookie = format!("FAKE-COOKIE-{number}");
    let user = User {
        id: UserId(number),
        name: format!("fake_{number}"),
        display_name: format!("fake_{number}"),
    };
    rig.api.users.lock().unwrap().insert(cookie.clone(), user);
    rig.engine.add_by_cookie(cookie.into()).await.unwrap()
}

async fn configure(rig: &Rig, change: impl FnOnce(&mut GroupConfig)) {
    let mut config = rig.engine.grouping().unwrap().config_or_default("Default");
    change(&mut config);
    rig.engine.save_group_config(config).await.unwrap();
}

async fn rotating(rig: &Rig, done_group: Option<&str>) {
    rig.engine.run_timed_switches();
    configure(rig, |c| {
        c.rotation = GroupRotation {
            enabled: true,
            source_group: None,
            done_group: done_group.map(str::to_owned),
        };
    })
    .await;
}

async fn pool(rig: &Rig, places: &[u64]) -> ServerPool {
    let pool = ServerPool {
        id: Uuid::new_v4(),
        name: "Fake pool".into(),
        servers: places
            .iter()
            .map(|&id| PoolServer {
                id: Uuid::new_v4(),
                name: format!("Server {id}"),
                target: place(id),
            })
            .collect(),
    };
    rig.engine.save_pool(pool.clone()).await.unwrap();
    pool
}

async fn done(rig: &Rig, account: AccountId) {
    rig.engine.set_done(&[account], true).await.unwrap();
}

async fn scans(rig: &Rig, count: usize) {
    for _ in 0..count {
        rig.engine.scan(NOW).await.unwrap();
    }
    tokio::task::yield_now().await;
}

fn launched(rig: &Rig) -> Vec<AccountId> {
    let all = rig.launcher.launched.lock().unwrap();
    all.iter().map(|(id, _)| *id).collect()
}

fn targets(rig: &Rig) -> Vec<JoinTarget> {
    rig.launcher.targets.lock().unwrap().clone()
}

fn closed(rig: &Rig) -> Vec<ProcessKey> {
    rig.processes.closed.lock().unwrap().clone()
}

fn group_of(rig: &Rig, account: AccountId) -> String {
    let accounts = rig.engine.accounts().unwrap();
    accounts
        .iter()
        .find(|a| a.id == account)
        .unwrap()
        .group
        .clone()
}

fn notices(events: &mut broadcast::Receiver<Event>) -> Vec<String> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            Event::Notice { message, .. } => Some(message),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn nothing_rotates_unless_the_group_asks() {
    let mut rig = Rig::new(true).await;
    add(&rig, 3).await;
    rig.engine.run_timed_switches();
    configure(&rig, |c| c.rotation.done_group = Some("Done".into())).await;
    rig.launch(rig.first).await;
    done(&rig, rig.first).await;
    scans(&rig, 3).await;
    assert!(closed(&rig).is_empty());
    assert_eq!(launched(&rig), [rig.first]);
    assert_eq!(group_of(&rig, rig.first), "Default");
}

#[tokio::test]
async fn a_finished_account_is_replaced_once_in_its_slot() {
    let mut rig = Rig::new(true).await;
    let third = add(&rig, 3).await;
    rotating(&rig, Some("Done")).await;
    let old = rig.launch(rig.first).await;
    rig.launch(rig.second).await;
    rig.processes.windows.lock().unwrap().insert(old, SPOT);
    scans(&rig, 1).await;

    done(&rig, rig.first).await;
    done(&rig, rig.first).await;
    scans(&rig, 1).await;
    let LaunchStage::Started { process: Some(new) } = rig.outcome(third).await else {
        panic!("not started");
    };
    scans(&rig, 4).await;
    done(&rig, rig.first).await;
    scans(&rig, 2).await;

    assert_eq!(closed(&rig), [old]);
    assert_eq!(launched(&rig), [rig.first, rig.second, third]);
    assert_eq!(targets(&rig)[2], place(1234));
    assert_eq!(rig.processes.windows.lock().unwrap().get(&new), Some(&SPOT));
    assert_eq!(group_of(&rig, rig.first), "Done");
    assert_eq!(group_of(&rig, third), "Default");
}

#[tokio::test]
async fn one_done_mark_starts_one_replacement_while_others_wait() {
    let mut rig = Rig::new(true).await;
    let third = add(&rig, 3).await;
    add(&rig, 4).await;
    rotating(&rig, None).await;
    let old = rig.launch(rig.first).await;
    scans(&rig, 1).await;
    done(&rig, rig.first).await;
    scans(&rig, 1).await;
    rig.outcome(rig.second).await;
    scans(&rig, 4).await;
    done(&rig, rig.first).await;
    scans(&rig, 4).await;
    assert_eq!(closed(&rig), [old]);
    assert_eq!(launched(&rig), [rig.first, rig.second]);
    assert!(!launched(&rig).contains(&third));
}

#[tokio::test]
async fn a_game_that_ends_before_the_next_scan_is_still_replaced() {
    let mut rig = Rig::new(true).await;
    rotating(&rig, None).await;
    let old = rig.launch(rig.first).await;
    scans(&rig, 1).await;
    done(&rig, rig.first).await;
    rig.kill(old);
    scans(&rig, 1).await;
    rig.outcome(rig.second).await;
    assert_eq!(launched(&rig), [rig.first, rig.second]);
    assert_eq!(group_of(&rig, rig.first), "Default");
}

#[tokio::test]
async fn an_account_without_a_client_is_only_moved() {
    let rig = Rig::new(true).await;
    rotating(&rig, Some("Done")).await;
    done(&rig, rig.first).await;
    scans(&rig, 3).await;
    assert!(launched(&rig).is_empty());
    assert_eq!(group_of(&rig, rig.first), "Done");
}

#[tokio::test]
async fn with_nobody_left_it_says_so_once() {
    let mut rig = Rig::new(true).await;
    rotating(&rig, None).await;
    let old = rig.launch(rig.first).await;
    rig.engine.set_done(&[rig.second], true).await.unwrap();
    scans(&rig, 1).await;
    let mut events = rig.engine.events();
    done(&rig, rig.first).await;
    scans(&rig, 4).await;
    assert_eq!(closed(&rig), [old]);
    assert_eq!(launched(&rig), [rig.first]);
    let said = notices(&mut events);
    let replaced = said.iter().filter(|m| m.contains("was not replaced"));
    assert_eq!(replaced.count(), 1, "{said:?}");
}

#[tokio::test]
async fn without_multi_instance_another_open_client_is_left_alone() {
    let mut rig = Rig::new(false).await;
    let third = add(&rig, 3).await;
    rotating(&rig, None).await;
    let first = rig.launch(rig.first).await;
    // Somebody else's client, as far as the finished account is concerned.
    let other = ProcessKey {
        pid: 90,
        started: 90,
    };
    rig.processes.running.lock().unwrap().push(ProcessSample {
        key: other,
        memory_bytes: 1 << 30,
        cpu_percent: 1.0,
        window_title: Some("Roblox".into()),
        is_tray: false,
        responding: Some(true),
    });
    scans(&rig, 1).await;
    let mut events = rig.engine.events();
    done(&rig, rig.first).await;
    scans(&rig, 3).await;
    assert!(closed(&rig).is_empty());
    assert_eq!(launched(&rig), [rig.first]);
    let said = notices(&mut events);
    let waiting = said.iter().filter(|m| m.contains("was not replaced"));
    assert_eq!(waiting.count(), 1, "{said:?}");

    rig.kill(other);
    scans(&rig, 2).await;
    rig.outcome(rig.second).await;
    assert_eq!(closed(&rig), [first]);
    assert_eq!(launched(&rig), [rig.first, rig.second]);
    assert!(!launched(&rig).contains(&third));
}

#[tokio::test]
async fn a_paused_queue_waits_and_a_mark_taken_back_cancels() {
    let mut rig = Rig::new(true).await;
    rotating(&rig, None).await;
    rig.launch(rig.first).await;
    scans(&rig, 1).await;
    rig.engine.set_queue_paused(true).unwrap();
    done(&rig, rig.first).await;
    scans(&rig, 2).await;
    assert!(closed(&rig).is_empty());

    rig.engine.set_done(&[rig.first], false).await.unwrap();
    rig.engine.set_queue_paused(false).unwrap();
    scans(&rig, 2).await;
    assert!(closed(&rig).is_empty());

    rig.engine.set_queue_paused(true).unwrap();
    done(&rig, rig.first).await;
    scans(&rig, 1).await;
    rig.engine.set_queue_paused(false).unwrap();
    scans(&rig, 1).await;
    rig.outcome(rig.second).await;
    assert_eq!(closed(&rig).len(), 1);
}

#[tokio::test]
async fn a_kicked_client_is_not_replaced() {
    let mut rig = Rig::new(true).await;
    rotating(&rig, Some("Done")).await;
    rig.launch(rig.first).await;
    let kicked = "[FLog::Network] Disconnection Notification. Reason: 267";
    rig.log(&[JOINING, JOINED, kicked]);
    scans(&rig, 1).await;
    done(&rig, rig.first).await;
    scans(&rig, 3).await;
    assert!(closed(&rig).is_empty());
    assert_eq!(launched(&rig), [rig.first]);
}

#[tokio::test]
async fn removal_waits_for_the_replacement() {
    let mut rig = Rig::new(true).await;
    rotating(&rig, None).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.general.remove_finished = true;
    rig.engine.set_settings(settings).await.unwrap();
    rig.launch(rig.first).await;
    scans(&rig, 1).await;
    rig.engine.set_queue_paused(true).unwrap();
    done(&rig, rig.first).await;
    scans(&rig, 3).await;
    assert_eq!(rig.engine.accounts().unwrap().len(), 2);

    rig.engine.set_queue_paused(false).unwrap();
    scans(&rig, 1).await;
    rig.outcome(rig.second).await;
    scans(&rig, 2).await;
    let left = rig.engine.accounts().unwrap();
    assert_eq!(left.iter().map(|a| a.id).collect::<Vec<_>>(), [rig.second]);
    assert_eq!(launched(&rig), [rig.first, rig.second]);
}

#[tokio::test]
async fn a_replacement_from_another_group_joins_and_takes_the_place() {
    let mut rig = Rig::new(true).await;
    let third = add(&rig, 3).await;
    rig.engine
        .edit_account(third, |a| a.group = "Waiting".into())
        .await
        .unwrap();
    let pool = pool(&rig, &[10, 20]).await;
    rotating(&rig, Some("Done")).await;
    configure(&rig, |c| {
        c.pool = Some(pool.id);
        c.mode = JoinMode::RoundRobin;
        c.rotation.source_group = Some("Waiting".into());
        c.windows.insert(rig.second, SPOT);
    })
    .await;
    rig.engine.launch_group("Default").unwrap();
    rig.outcome(rig.first).await;
    rig.outcome(rig.second).await;
    scans(&rig, 1).await;

    done(&rig, rig.second).await;
    scans(&rig, 1).await;
    rig.outcome(third).await;
    scans(&rig, 3).await;
    assert_eq!(launched(&rig), [rig.first, rig.second, third]);
    assert_eq!(targets(&rig)[2], place(20));
    let config = rig.engine.grouping().unwrap().config_or_default("Default");
    assert_eq!(config.windows, [(third, SPOT)].into());
    let all = rig.engine.accounts().unwrap();
    let new = all.iter().find(|a| a.id == third).unwrap();
    assert!(new.is_in("Default") && new.is_in("Waiting"));
    assert_eq!(new.playing_in.as_deref(), Some("Default"));
    assert_eq!(group_of(&rig, rig.second), "Done");
}

/// Its other group rotates, but it was launched from this one.
#[tokio::test]
async fn only_the_group_it_was_launched_from_replaces_it() {
    let mut rig = Rig::new(true).await;
    rotating(&rig, None).await;
    rig.engine.create_group("Other").await.unwrap();
    rig.engine
        .set_members("Other", &[rig.first], true)
        .await
        .unwrap();
    let mut other = rig.engine.grouping().unwrap().config_or_default("Other");
    other.default_place = Some(PlaceId(5));
    rig.engine.save_group_config(other).await.unwrap();
    rig.engine.launch_group("Other").unwrap();
    rig.outcome(rig.first).await;
    scans(&rig, 1).await;
    done(&rig, rig.first).await;
    scans(&rig, 3).await;
    assert!(closed(&rig).is_empty());
    assert_eq!(launched(&rig), [rig.first]);
}

#[tokio::test]
async fn a_group_launch_takes_those_that_can_start() {
    let mut rig = Rig::new(true).await;
    let third = add(&rig, 3).await;
    let fourth = add(&rig, 4).await;
    let pool = pool(&rig, &[10, 20]).await;
    configure(&rig, |c| {
        c.pool = Some(pool.id);
        c.mode = JoinMode::RoundRobin;
    })
    .await;
    done(&rig, rig.second).await;
    assert_eq!(rig.engine.launch_group("Default").unwrap(), 3);
    for id in [rig.first, third, fourth] {
        rig.outcome(id).await;
    }
    assert_eq!(launched(&rig), [rig.first, third, fourth]);
    assert_eq!(targets(&rig), [10, 20, 10].map(place));

    // All running: nothing more, and it says why.
    scans(&rig, 1).await;
    let mut events = rig.engine.events();
    assert_eq!(rig.engine.launch_group("Default").unwrap(), 0);
    assert_eq!(notices(&mut events).len(), 1);
}

#[tokio::test]
async fn a_group_launch_needs_multi_instance_and_a_place() {
    let mut rig = Rig::new(false).await;
    assert_eq!(rig.engine.launch_group("Default").unwrap(), 0);
    configure(&rig, |c| c.default_place = Some(PlaceId(5))).await;
    assert!(matches!(
        rig.engine.launch_group("Default"),
        Err(EngineError::Launch(LaunchError::NeedsMultiInstance))
    ));
    done(&rig, rig.second).await;
    assert_eq!(rig.engine.launch_group("Default").unwrap(), 1);
    rig.outcome(rig.first).await;
    assert_eq!(targets(&rig), [place(5)]);
}

#[tokio::test]
async fn data_from_elsewhere_arrives_with_rotation_off() {
    let rig = Rig::new(true).await;
    rotating(&rig, None).await;
    let off = |rig: &Rig| rig.engine.grouping().unwrap().configs[0].rotation.enabled;
    rig.engine.flush().await.unwrap();
    rig.engine
        .commit_import(ImportPreview::default(), false)
        .await
        .unwrap();
    assert!(!off(&rig));

    rotating(&rig, None).await;
    let newest = rig.engine.backups().await.unwrap()[0].name.clone();
    rig.engine
        .restore_backup(newest, VaultKey::WindowsUser)
        .await
        .unwrap();
    assert!(!off(&rig));
}

#[tokio::test]
async fn pools_and_groups_are_checked_and_accounts_forgotten() {
    let rig = Rig::new(true).await;
    let mut pool = pool(&rig, &[10]).await;
    pool.servers[0].target = JoinTarget::PrivateServer {
        place: PlaceId(0),
        link_code: PrivateCode("FAKE-LINK".into()),
        access_code: None,
    };
    let why = rig.engine.save_pool(pool.clone()).await.unwrap_err();
    assert!(!format!("{why:?} {}", why.explain().message).contains("FAKE"));
    let mut config = rig.engine.grouping().unwrap().config_or_default("Default");
    config.rotation.done_group = Some("Default".into());
    assert!(rig.engine.save_group_config(config).await.is_err());

    let server = pool.servers[0].id;
    configure(&rig, |c| {
        c.pool = Some(pool.id);
        c.assigned.insert(rig.first, server);
    })
    .await;
    rig.engine.remove_accounts(&[rig.first]).await.unwrap();
    assert!(
        rig.engine.grouping().unwrap().configs[0]
            .assigned
            .is_empty()
    );
    assert_eq!(rig.engine.accounts().unwrap()[0].state.kind, StateKind::Ok);
}

#[tokio::test]
async fn assigned_servers_are_used_until_the_pool_is_removed() {
    let mut rig = Rig::new(true).await;
    let pool = pool(&rig, &[10, 20]).await;
    configure(&rig, |c| {
        c.pool = Some(pool.id);
        c.mode = JoinMode::Assigned;
        c.assigned.insert(rig.first, pool.servers[1].id);
        c.default_place = Some(PlaceId(7));
    })
    .await;
    rig.engine.launch_group("Default").unwrap();
    rig.outcome(rig.first).await;
    rig.outcome(rig.second).await;
    assert_eq!(targets(&rig), [20, 7].map(place));
    rig.engine.remove_pool(pool.id).await.unwrap();
    let config = rig.engine.grouping().unwrap().config_or_default("Default");
    assert!(config.pool.is_none() && config.assigned.is_empty());
}

#[tokio::test]
async fn moving_an_account_reuses_a_group_and_leaves_nothing_behind() {
    let rig = Rig::new(true).await;
    rig.engine.create_group("Farm").await.unwrap();
    let to = |group: &'static str| {
        rig.engine
            .edit_account(rig.first, move |a| a.list_under(group.to_owned()))
    };
    to("farm ").await.unwrap();
    assert_eq!(rig.engine.groups().unwrap(), ["Default", "Farm"]);
    assert_eq!(group_of(&rig, rig.first), "Farm");
    let mut config = rig.engine.grouping().unwrap().config_or_default("Farm");
    config.places.insert(rig.first, place(3));
    config.windows.insert(rig.first, SPOT);
    rig.engine.save_group_config(config).await.unwrap();
    to("Default").await.unwrap();
    let config = rig.engine.grouping().unwrap().config_or_default("Farm");
    assert!(config.places.is_empty() && config.windows.is_empty());
    let long: &'static str = "x".repeat(51).leak();
    assert!(to(long).await.is_err());
    assert_eq!(group_of(&rig, rig.first), "Default");
}
