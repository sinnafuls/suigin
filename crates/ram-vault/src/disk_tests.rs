use std::time::Duration;

use ram_core::schedule::ListOwner;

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
