use std::time::Duration;

use ram_core::groups::{PoolServer, ServerPool};
use ram_core::schedule::ListOwner;
use ram_core::{JoinTarget, PlaceId, PrivateCode};

use super::*;

#[test]
fn a_file_from_before_schedules_opens_with_everything_off() {
    let written = encode(&VaultData::default()).unwrap();
    let mut old: serde_json::Value = serde_json::from_slice(&written).unwrap();
    let file = old.as_object_mut().unwrap();
    assert!(file.remove("schedules").is_some());
    assert!(file.remove("completion_webhook").is_some());
    let launch = old["settings"]["launch"].as_object_mut().unwrap();
    assert!(launch.remove("min_launch_gap").is_some());

    let data = decode(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(data.schedules, Schedules::default());
    assert!(data.secrets.completion_webhook.is_none());
    assert_eq!(data.settings.launch.min_launch_gap, None);
}

#[test]
fn schedules_and_the_address_survive_a_round_trip() {
    let mut data = VaultData::default();
    data.schedules.switch_mut("a").enabled = true;
    data.schedules.list_mut(&ListOwner::Group("a".into())).at = 2;
    data.secrets.completion_webhook = Some("https://example.com/FAKE".into());
    data.settings.launch.min_launch_gap = Some(Duration::from_secs(60));
    let read = decode(&encode(&data).unwrap()).unwrap();
    assert_eq!(read.schedules, data.schedules);
    let hook = read.secrets.completion_webhook.unwrap();
    assert_eq!(hook.expose(), "https://example.com/FAKE");
    assert_eq!(
        read.settings.launch.min_launch_gap,
        Some(Duration::from_secs(60))
    );
}

#[test]
fn a_file_from_before_proxies_opens_with_them_and_the_scan_off() {
    let mut data = VaultData::default();
    data.secrets.proxies = Some("http://FAKE:FAKE@a.example:1".into());
    let written = encode(&data).unwrap();
    let read = decode(&written).unwrap();
    assert_eq!(
        read.secrets.proxies.unwrap().expose(),
        "http://FAKE:FAKE@a.example:1"
    );

    let mut old: serde_json::Value = serde_json::from_slice(&written).unwrap();
    assert!(old.as_object_mut().unwrap().remove("proxies").is_some());
    let settings = old["settings"].as_object_mut().unwrap();
    assert!(settings.remove("proxies").is_some());
    assert!(settings.remove("memory").is_some());
    let data = decode(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(data.secrets.proxies.is_none());
    assert!(!data.settings.proxies.on() && !data.settings.memory.on());
}

#[test]
fn a_file_from_before_the_last_utilities_opens_with_them_off() {
    let mut data = VaultData::default();
    data.accounts.push(AccountRecord {
        account: Account::default(),
        cookie: None,
        password: None,
    });
    data.secrets.error_report_url = Some("https://reports.example/FAKE".into());
    data.secrets.error_report_token = Some("FAKE-SERVICE-TOKEN".into());
    let written = encode(&data).unwrap();
    let read = decode(&written).unwrap();
    let token = read.secrets.error_report_token.unwrap();
    assert_eq!(token.expose(), "FAKE-SERVICE-TOKEN");
    assert!(read.secrets.error_report_url.is_some());

    let mut old: serde_json::Value = serde_json::from_slice(&written).unwrap();
    let file = old.as_object_mut().unwrap();
    assert!(file.remove("error_report_url").is_some());
    assert!(file.remove("error_report_token").is_some());
    let settings = old["settings"].as_object_mut().unwrap();
    assert!(settings.remove("unlocker").is_some());
    assert!(settings.remove("reports").is_some());
    let system = settings["system"].as_object_mut().unwrap();
    assert!(system.remove("hide_window_buttons").is_some());
    let account = old["accounts"][0]["account"].as_object_mut().unwrap();
    assert!(account.remove("watch").is_some());

    let data = decode(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(data.secrets.error_report_url.is_none());
    assert!(data.secrets.error_report_token.is_none());
    assert!(!data.settings.unlocker.on() && !data.settings.reports.on());
    assert!(!data.settings.system.hide_window_buttons);
    assert_eq!(data.accounts[0].account.watch, Default::default());
}

#[test]
fn pools_and_groups_survive_a_round_trip_and_older_files_open_without_them() {
    let mut data = VaultData::default();
    data.grouping.pools.push(ServerPool {
        id: Default::default(),
        name: "Fake".into(),
        servers: vec![PoolServer {
            id: Default::default(),
            name: "Private".into(),
            target: JoinTarget::PrivateServer {
                place: PlaceId(1),
                link_code: PrivateCode("FAKE-LINK".into()),
                access_code: None,
            },
        }],
    });
    let written = encode(&data).unwrap();
    assert_eq!(decode(&written).unwrap().grouping, data.grouping);

    let mut old: serde_json::Value = serde_json::from_slice(&written).unwrap();
    assert!(old.as_object_mut().unwrap().remove("grouping").is_some());
    let read = decode(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(read.grouping, Grouping::default());
}

#[test]
fn a_webshare_key_round_trips_and_older_files_open_without_one() {
    let mut data = VaultData::default();
    data.secrets.webshare_api_key = Some("FAKE-WEBSHARE-KEY".into());
    let written = encode(&data).unwrap();
    let read = decode(&written).unwrap();
    assert_eq!(
        read.secrets.webshare_api_key.unwrap().expose(),
        "FAKE-WEBSHARE-KEY"
    );

    let mut old: serde_json::Value = serde_json::from_slice(&written).unwrap();
    assert!(
        old.as_object_mut()
            .unwrap()
            .remove("webshare_api_key")
            .is_some()
    );
    let read = decode(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(read.secrets.webshare_api_key.is_none());
    assert_eq!(
        read.settings.proxies.source,
        ram_core::settings::ProxySource::List
    );
    assert!(read.settings.proxies.webshare_country.is_empty());
}
