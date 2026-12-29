//! A group's server strategy.

use super::*;
use crate::{Located, RegionLookup};
use async_trait::async_trait;
use ram_core::account::JobId;
use ram_core::groups::{GroupConfig, JoinMode, PoolServer, ServerPool, ServerStrategy};
use ram_core::roblox::GameServer;
use std::net::IpAddr;

fn job(n: u128) -> JobId {
    JobId(Uuid::from_u128(n))
}

fn server(n: u128, playing: u32) -> GameServer {
    GameServer {
        job: job(n),
        playing,
        max_players: 10,
        ping_ms: None,
        fps: None,
        player_tokens: Vec::new(),
    }
}

fn joins(n: u128) -> JoinTarget {
    JoinTarget::Server {
        place: PlaceId(5),
        job: job(n),
    }
}

/// Both accounts are in "Farm", which goes to place 5.
async fn farm(config: GroupConfig, servers: Vec<GameServer>) -> Rig {
    let rig = Rig::new(true).await;
    for id in [rig.first, rig.second] {
        rig.engine
            .edit_account(id, |a| a.join("Farm"))
            .await
            .unwrap();
    }
    let config = GroupConfig {
        group: "Farm".to_owned(),
        default_place: Some(PlaceId(5)),
        ..config
    };
    rig.engine.save_group_config(config).await.unwrap();
    *rig.api.servers.lock().unwrap() = servers;
    rig
}

fn strategy(server_strategy: ServerStrategy) -> GroupConfig {
    GroupConfig {
        server_strategy,
        ..GroupConfig::default()
    }
}

/// Launches the group and returns where its two accounts were sent.
async fn launched(rig: &mut Rig) -> Vec<JoinTarget> {
    rig.engine.launch_group("Farm").unwrap();
    while rig.launches() < 2 {
        tokio::task::yield_now().await;
    }
    rig.launcher.targets.lock().unwrap().clone()
}

#[tokio::test]
async fn a_group_launch_shares_the_server_with_room_for_all() {
    let servers = vec![server(1, 9), server(2, 7), server(3, 2)];
    let mut rig = farm(strategy(ServerStrategy::BestFit), servers).await;
    assert_eq!(launched(&mut rig).await, [joins(2), joins(2)]);
}

#[tokio::test]
async fn a_server_that_filled_up_is_replaced() {
    let mut rig = farm(strategy(ServerStrategy::Fullest), vec![server(1, 9)]).await;
    let mut all = rig.engine.events();
    launched(&mut rig).await;
    // Later the server is full, and an account is launched again.
    *rig.api.servers.lock().unwrap() = vec![server(1, 10), server(2, 4)];
    rig.launcher.processes.running.lock().unwrap().clear();
    let first = rig.first;
    rig.engine.launch_again(first).unwrap();
    while rig.launches() < 3 {
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.launcher.targets.lock().unwrap()[2], joins(2));
    assert!(
        std::iter::from_fn(|| all.try_recv().ok())
            .all(|e| !matches!(e, Event::Notice { message, .. }
                if message.starts_with("No public server fits")))
    );
}

#[tokio::test]
async fn nothing_fitting_is_said_once_and_the_group_joins_normally() {
    let mut rig = farm(strategy(ServerStrategy::BestFit), vec![server(1, 10)]).await;
    let mut all = rig.engine.events();
    assert_eq!(launched(&mut rig).await, [place(5), place(5)]);
    let said = std::iter::from_fn(|| all.try_recv().ok()).filter(|event| {
        matches!(event, Event::Notice { message, .. }
            if message.starts_with("No public server fits"))
    });
    assert_eq!(said.count(), 1);
}

#[tokio::test]
async fn off_and_a_pool_leave_the_target_alone() {
    let mut rig = farm(strategy(ServerStrategy::Off), vec![server(1, 5)]).await;
    assert_eq!(launched(&mut rig).await, [place(5), place(5)]);
    assert!(!rig.api.calls().contains(&"servers"));

    let pool = ServerPool {
        id: Uuid::from_u128(1),
        name: "Pool".to_owned(),
        servers: vec![PoolServer {
            id: Uuid::from_u128(2),
            name: "One".to_owned(),
            target: place(9),
        }],
    };
    let config = GroupConfig {
        mode: JoinMode::RoundRobin,
        pool: Some(pool.id),
        ..strategy(ServerStrategy::BestFit)
    };
    let mut rig = farm(GroupConfig::default(), vec![server(1, 5)]).await;
    rig.engine.save_pool(pool).await.unwrap();
    let config = GroupConfig {
        group: "Farm".to_owned(),
        ..config
    };
    rig.engine.save_group_config(config).await.unwrap();
    assert_eq!(launched(&mut rig).await, [place(9), place(9)]);
    assert!(!rig.api.calls().contains(&"servers"));
}

/// The server is in the region named by its address's last number.
struct Numbered;

#[async_trait]
impl RegionLookup for Numbered {
    async fn region(&self, _address: &str, _format: &str, ip: IpAddr) -> Located {
        let near = ip.to_string().ends_with(".2");
        Located::Region(if near { "Near, XX" } else { "Far, XX" }.to_owned())
    }
}

#[tokio::test]
async fn only_a_server_in_the_wanted_region_is_taken() {
    let config = GroupConfig {
        server_region: "near".to_owned(),
        ..strategy(ServerStrategy::Fullest)
    };
    let mut rig = farm(config, vec![server(1, 8), server(2, 3)]).await;
    for n in [1u8, 2] {
        let ip = IpAddr::from([192, 0, 2, n]);
        rig.api.addresses.lock().unwrap().insert(job(n.into()), ip);
    }
    rig.engine.locate_with(Arc::new(Numbered));
    let mut settings = rig.engine.settings().unwrap();
    settings.regions.enabled = true;
    settings.regions.notice_accepted = true;
    settings.regions.lookup_address = "https://lookup.example/<ip>".to_owned();
    rig.engine.set_settings(settings).await.unwrap();
    assert_eq!(launched(&mut rig).await, [joins(2), joins(2)]);
    let probes = rig
        .api
        .calls()
        .iter()
        .filter(|c| **c == "probe_server")
        .count();
    assert_eq!(probes, 2, "each server is asked about once");
}
