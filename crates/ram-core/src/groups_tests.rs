use super::*;
use crate::PrivateCode;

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
                ..GroupRotation::default()
            },
            ..GroupConfig::default()
        }],
    };
    grouping.switch_off();
    assert!(!grouping.configs[0].rotation.enabled);
    grouping.prune();
    assert_eq!(grouping.configs[0].assigned.len(), 1);
    grouping.pools.clear();
    grouping.prune();
    assert_eq!(grouping.configs[0].pool, None);
    assert!(grouping.configs[0].assigned.is_empty());
}

#[test]
fn an_account_in_several_groups_follows_the_one_it_was_launched_from() {
    let with = |group: &str, max_attempts| GroupConfig {
        group: group.to_owned(),
        relaunch: RelaunchPolicy {
            enabled: true,
            max_attempts,
            ..RelaunchPolicy::default()
        },
        ..GroupConfig::default()
    };
    let grouping = Grouping {
        configs: vec![with("A", 1), with("B", 2)],
        ..Grouping::default()
    };
    let mut account = Account {
        group: "A".to_owned(),
        ..Account::default()
    };
    account.join("B");
    assert_eq!(account.groups().collect::<Vec<_>>(), ["A", "B"]);
    assert_eq!(grouping.relaunch_for(&account).max_attempts, 1);
    account.playing_in = Some("B".to_owned());
    assert_eq!(grouping.relaunch_for(&account).max_attempts, 2);
    // It has left that group since.
    account.leave("B");
    assert_eq!(grouping.relaunch_for(&account).max_attempts, 1);
    account.leave("A");
    assert_eq!(account.group, crate::account::DEFAULT_GROUP);
}

#[test]
fn moving_keeps_the_other_groups() {
    let mut account = Account {
        group: "A".to_owned(),
        ..Account::default()
    };
    account.join("B");
    account.move_to("B", "Done");
    assert_eq!(account.groups().collect::<Vec<_>>(), ["A", "Done"]);
    account.move_to("A", "Done");
    assert_eq!(account.groups().collect::<Vec<_>>(), ["Done"]);
}

#[test]
fn the_game_in_a_group_comes_before_the_saved_one() {
    let (one, two) = (AccountId::random(), AccountId::random());
    let mut grouping = Grouping::default();
    grouping.config_mut("A").places.insert(one, place(3));
    let saved = place(4);
    let target = |g: &Grouping, id| g.group_target("A", id, 0, Some(&saved));
    assert_eq!(target(&grouping, one), Some(place(3)));
    assert_eq!(target(&grouping, two), Some(place(4)));
    grouping.hand_over("A", one, two);
    assert_eq!(target(&grouping, two), Some(place(3)));
    assert_eq!(target(&grouping, one), Some(place(4)));
}

#[test]
fn renaming_and_removing_reach_the_groups_that_point_there() {
    let mut grouping = Grouping::default();
    grouping.config_mut("Alts");
    grouping.config_mut("Farm").rotation = GroupRotation {
        enabled: true,
        source_group: Some("Alts".to_owned()),
        done_group: Some("Done".to_owned()),
    };
    grouping.rename("Alts", "Spare");
    let source = |g: &Grouping| g.config("Farm").unwrap().rotation.source_group.clone();
    assert_eq!(source(&grouping).as_deref(), Some("Spare"));
    assert!(grouping.config("Spare").is_some());
    grouping.remove("Spare");
    assert_eq!(source(&grouping), None);
    assert!(!grouping.config("Farm").unwrap().rotation.enabled);
}
