use super::*;
use crate::PrivateCode;
use crate::settings::SessionEntry;

fn place(id: u64) -> JoinTarget {
    JoinTarget::Place { place: PlaceId(id) }
}

fn private(code: &str) -> JoinTarget {
    JoinTarget::PrivateServer {
        place: PlaceId(9),
        link_code: PrivateCode(code.to_owned()),
        access_code: None,
    }
}

fn pool(targets: &[JoinTarget]) -> ServerPool {
    ServerPool {
        id: Uuid::from_u128(1),
        name: "Fake pool".to_owned(),
        servers: targets
            .iter()
            .enumerate()
            .map(|(at, target)| PoolServer {
                id: Uuid::from_u128(10 + at as u128),
                name: format!("Server {at}"),
                target: target.clone(),
            })
            .collect(),
    }
}

#[test]
fn each_mode_picks_its_server_or_none() {
    let two = pool(&[place(1), place(2)]);
    let empty = pool(&[]);
    let second = Some(Uuid::from_u128(11));
    let gone = Some(Uuid::from_u128(99));
    use JoinMode::{Assigned, None as Off, RoundRobin};
    for (pool, mode, turn, assigned, expected) in [
        (Some(&two), Off, 0, second, Option::None),
        (Some(&two), RoundRobin, 0, Option::None, Some(1)),
        (Some(&two), RoundRobin, 1, Option::None, Some(2)),
        (Some(&two), RoundRobin, 2, Option::None, Some(1)),
        (Some(&two), Assigned, 0, second, Some(2)),
        (Some(&two), Assigned, 0, gone, Option::None),
        (Some(&two), Assigned, 0, Option::None, Option::None),
        (Some(&empty), RoundRobin, 3, Option::None, Option::None),
        (Option::None, RoundRobin, 0, Option::None, Option::None),
    ] {
        let picked = pool_target(pool, mode, turn, assigned);
        assert_eq!(picked, expected.map(place), "{mode:?} {turn}");
    }
}

#[test]
fn a_group_falls_back_to_the_saved_game_and_then_the_default_place() {
    let account = AccountId::random();
    let mut grouping = Grouping::default();
    assert_eq!(grouping.group_target("A", account, 0, None), None);
    grouping.configs.push(GroupConfig {
        group: "A".to_owned(),
        default_place: Some(PlaceId(5)),
        mode: JoinMode::RoundRobin,
        pool: Some(Uuid::from_u128(1)),
        ..GroupConfig::default()
    });
    // The pool is not there.
    assert_eq!(grouping.group_target("A", account, 0, None), Some(place(5)));
    let saved = grouping.group_target("A", account, 0, Some(&place(6)));
    assert_eq!(saved, Some(place(6)));
    grouping.pools.push(pool(&[place(1)]));
    let pooled = grouping.group_target("A", account, 4, Some(&place(6)));
    assert_eq!(pooled, Some(place(1)));
}

#[test]
fn a_session_without_a_pool_keeps_its_targets() {
    let mut session = Session {
        id: Uuid::from_u128(3),
        name: "s".to_owned(),
        entries: (7..9)
            .map(|n| SessionEntry {
                account: AccountId::random(),
                target: place(n),
                window: None,
                server: None,
            })
            .collect(),
        hotkey: None,
        pool: None,
        mode: JoinMode::RoundRobin,
        rotation: Default::default(),
    };
    let grouping = Grouping {
        pools: vec![pool(&[place(1)])],
        configs: Vec::new(),
    };
    assert_eq!(grouping.session_target(&session, 1), Some(place(8)));
    session.pool = Some(Uuid::from_u128(1));
    assert_eq!(grouping.session_target(&session, 1), Some(place(1)));
    assert_eq!(grouping.session_target(&session, 2), None);
}

#[test]
fn pools_are_checked_without_quoting_a_link() {
    assert_eq!(pool(&[place(1), private("FAKE-LINK")]).check(), Ok(()));
    let follow = JoinTarget::FollowUser {
        user: crate::UserId(1),
    };
    let long = private(&"x".repeat(MAX_LINK_CHARS + 1));
    for bad in [place(0), private(""), long, follow] {
        assert!(pool(&[bad]).check().is_err());
    }
    let mut named = pool(&[private("FAKE-LINK")]);
    assert!(!format!("{named:?}").contains("FAKE"));
    named.name = " ".to_owned();
    assert!(named.check().is_err());
    named.name = "x".repeat(MAX_NAME_CHARS + 1);
    assert!(named.check().is_err());
    let mut twice = pool(&[place(1), place(2)]);
    twice.servers[1].id = twice.servers[0].id;
    assert!(twice.check().is_err());
}

#[test]
fn old_data_opens_with_everything_off() {
    let grouping: Grouping = serde_json::from_str("{}").unwrap();
    assert_eq!(grouping, Grouping::default());
    let session: Session = serde_json::from_str(
        r#"{"id":"00000000-0000-0000-0000-000000000001","name":"old","hotkey":null,
            "entries":[{"account":"00000000-0000-0000-0000-000000000002",
                        "target":{"kind":"place","place":1},"window":null}]}"#,
    )
    .unwrap();
    assert_eq!((session.pool, session.mode), (None, JoinMode::None));
    assert!(!session.rotation.enabled);
    assert_eq!(session.entries[0].server, None);
    let config: GroupConfig = serde_json::from_str(r#"{"group":"A"}"#).unwrap();
    assert!(!config.rotation.enabled);
    assert!(!config.relaunch.enabled);
}

#[test]
fn group_rejoin_applies_to_following_accounts_only() {
    let mut grouping = Grouping::default();
    let own = RelaunchPolicy {
        enabled: true,
        max_attempts: 2,
        ..RelaunchPolicy::default()
    };
    let group = RelaunchPolicy {
        enabled: true,
        max_attempts: 7,
        ..RelaunchPolicy::default()
    };
    let mut account = Account {
        group: "Farm".to_owned(),
        relaunch: own.clone(),
        ..Account::default()
    };
    // No group rules: the account's own rules apply.
    assert_eq!(grouping.relaunch_for(&account), own);
    grouping.configs.push(GroupConfig {
        group: "Farm".to_owned(),
        relaunch: group.clone(),
        ..GroupConfig::default()
    });
    // Following the group: the group's rules win.
    assert_eq!(grouping.relaunch_for(&account), group);
    // Opting out keeps the account's own rules.
    account.follow_group_relaunch = false;
    assert_eq!(grouping.relaunch_for(&account), own);
    // A group with rejoin off falls back to the account's own rules.
    account.follow_group_relaunch = true;
    grouping.configs[0].relaunch.enabled = false;
    assert_eq!(grouping.relaunch_for(&account), own);
    // Switching off turns group rejoin off too.
    grouping.configs[0].relaunch.enabled = true;
    grouping.switch_off();
    assert!(!grouping.configs[0].relaunch.enabled);
}

#[test]
fn switching_off_and_pruning() {
    let account = AccountId::random();
    let mut grouping = Grouping {
        pools: vec![pool(&[place(1)])],
        configs: vec![GroupConfig {
            pool: Some(Uuid::from_u128(1)),
            assigned: [(account, Uuid::from_u128(10))].into(),
            rotation: GroupRotation {
                enabled: true,
                done_group: None,
            },
            ..GroupConfig::default()
        }],
    };
    grouping.switch_off();
    assert!(!grouping.configs[0].rotation.enabled);
    grouping.prune(&mut []);
    assert_eq!(grouping.configs[0].assigned.len(), 1);
    grouping.pools.clear();
    grouping.prune(&mut []);
    assert_eq!(grouping.configs[0].pool, None);
    assert!(grouping.configs[0].assigned.is_empty());
}
