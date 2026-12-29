use ram_core::account::PlaceId;
use ram_core::groups::ServerPool;
use ram_core::instance::RelaunchPolicy;
use ram_core::{Account, AccountRecord};
use serde_json::json;

use super::super::{decode, encode};
use super::*;

fn account(name: &str, group: &str) -> AccountRecord {
    AccountRecord {
        account: Account {
            username: name.to_owned(),
            group: group.to_owned(),
            ..Account::default()
        },
        cookie: Some("FAKE-COOKIE".into()),
        password: None,
    }
}

fn place(id: u64) -> JoinTarget {
    JoinTarget::Place { place: PlaceId(id) }
}

/// Opens `data` as an older version wrote it, with these sessions.
fn opened(data: &VaultData, sessions: serde_json::Value) -> VaultData {
    let mut file: serde_json::Value = serde_json::from_slice(&encode(data).unwrap()).unwrap();
    file["sessions"] = sessions;
    decode(&serde_json::to_vec(&file).unwrap()).unwrap()
}

fn session(name: &str, ids: &[AccountId]) -> serde_json::Value {
    let entries: Vec<_> = ids
        .iter()
        .map(|id| {
            json!({"account": id, "target": {"kind": "place", "place": 7},
                   "window": {"x": 1, "y": 2, "width": 3, "height": 4}})
        })
        .collect();
    json!({"id": Uuid::from_u128(1), "name": name, "entries": entries, "hotkey": "Ctrl+Alt+1"})
}

#[test]
fn a_session_joins_the_group_of_its_name_and_keeps_its_settings() {
    let pool = Uuid::from_u128(5);
    let mut data = VaultData {
        accounts: vec![account("a", "Samurai"), account("b", "Samurai")],
        ..VaultData::default()
    };
    data.grouping.pools.push(ServerPool {
        id: pool,
        name: "p".to_owned(),
        servers: Vec::new(),
    });
    let config = data.grouping.config_mut("Samurai");
    config.pool = Some(pool);
    config.mode = JoinMode::RoundRobin;
    config.relaunch = RelaunchPolicy {
        enabled: true,
        max_attempts: 9,
        ..RelaunchPolicy::default()
    };
    let ids: Vec<_> = data.accounts.iter().map(|r| r.account.id).collect();
    let gone = AccountId::random();
    let read = opened(&data, json!([session("samurai", &[ids[0], ids[1], gone])]));

    assert_eq!(read.grouping.configs.len(), 1);
    let config = read.grouping.config("Samurai").unwrap();
    assert_eq!(
        (config.pool, config.mode),
        (Some(pool), JoinMode::RoundRobin)
    );
    assert_eq!(config.relaunch.max_attempts, 9);
    assert_eq!(config.hotkey.as_deref(), Some("Ctrl+Alt+1"));
    assert_eq!(config.places.get(&ids[0]), Some(&place(7)));
    assert_eq!(config.windows.len(), 2);
    assert!(!config.places.contains_key(&gone));
    assert!(
        read.accounts
            .iter()
            .all(|r| r.account.other_groups.is_empty())
    );

    // Written again it has no session left, so nothing is converted twice.
    let again = decode(&encode(&read).unwrap()).unwrap();
    assert_eq!(again.grouping, read.grouping);
    assert_eq!(again.accounts[0].account, read.accounts[0].account);
}

#[test]
fn a_group_with_others_in_it_is_left_alone() {
    let data = VaultData {
        accounts: vec![account("a", "Farm"), account("b", "Farm")],
        ..VaultData::default()
    };
    let first = data.accounts[0].account.id;
    let read = opened(&data, json!([session("Farm", &[first])]));
    assert!(read.grouping.config("Farm").is_none());
    assert!(read.grouping.config("Farm 2").is_some());
    let groups = |at: usize| read.accounts[at].account.groups().collect::<Vec<_>>();
    assert_eq!(groups(0), ["Farm", "Farm 2"]);
    assert_eq!(groups(1), ["Farm"]);
}

#[test]
fn replacements_still_come_from_where_the_accounts_are_listed() {
    let rotating = |ids: &[AccountId], source: Option<&str>| {
        let mut session = session("Farm", ids);
        session["rotation"] = json!({"enabled": true, "source_group": source});
        json!([session])
    };
    let data = VaultData {
        accounts: vec![
            account("a", "Alts"),
            account("b", "Alts"),
            account("c", "Mine"),
        ],
        ..VaultData::default()
    };
    let ids: Vec<_> = data.accounts.iter().map(|r| r.account.id).collect();
    let rotation = |sessions| {
        let read = opened(&data, sessions);
        assert!(read.converted);
        read.grouping.config("Farm").unwrap().rotation.clone()
    };
    let one = rotation(rotating(&ids[..2], None));
    assert!(one.enabled);
    assert_eq!(one.source_group.as_deref(), Some("Alts"));
    let chosen = rotation(rotating(&ids, Some("Spare")));
    assert!(chosen.enabled);
    assert_eq!(chosen.source_group.as_deref(), Some("Spare"));
    // Listed under two groups: nothing is guessed.
    assert!(!rotation(rotating(&ids, None)).enabled);
}

#[test]
fn an_account_of_several_sessions_is_in_each_group() {
    let data = VaultData {
        accounts: vec![account("a", "Default")],
        ..VaultData::default()
    };
    let id = data.accounts[0].account.id;
    let long = "x".repeat(MAX_NAME_CHARS + 20);
    let all = json!([
        session("One", &[id]),
        session(" ", &[id]),
        session(&long, &[id])
    ]);
    let read = opened(&data, all);
    let groups: Vec<_> = read.accounts[0].account.groups().collect();
    let cut = "x".repeat(MAX_NAME_CHARS);
    assert_eq!(groups, ["Default", "One", "Session", cut.as_str()]);
}
