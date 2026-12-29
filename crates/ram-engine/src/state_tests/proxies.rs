//! Session checks through proxies, against the fake API.

use ram_core::settings::{ProxyMode, ProxySource};
use ram_core::traits::WebShareConfig;

use super::*;

const LIST: &str = "http://FAKE-USER:FAKE-PASS@a.example:1\nb.example:2";

async fn rig(on: bool, direct: bool) -> Rig {
    let rig = Rig::new(2).await;
    rig.engine
        .set_proxies(Some(SecretString::from(LIST)))
        .await
        .unwrap();
    let mut settings = rig.engine.settings().unwrap();
    settings.proxies.enabled = on;
    settings.proxies.notice_accepted = on;
    settings.proxies.allow_direct_fallback = direct;
    rig.engine.set_settings(settings).await.unwrap();
    rig
}

fn routes(rig: &Rig) -> Vec<Vec<Option<String>>> {
    rig.api.routes.lock().unwrap().clone()
}

const A: &str = "http://FAKE-USER:FAKE-PASS@a.example:1";
const B: &str = "http://b.example:2";

#[tokio::test]
async fn proxies_are_off_until_turned_on_and_only_checks_use_them() {
    let off = rig(false, false).await;
    off.engine.check_one(off.ids[0]).await.unwrap();
    assert!(routes(&off).is_empty());

    let on = rig(true, false).await;
    on.engine.sign_out_others(on.ids[1]).await.unwrap();
    assert!(routes(&on).is_empty());
    on.engine.check_one(on.ids[0]).await.unwrap();
    on.engine.check_one(on.ids[0]).await.unwrap();
    let expected = [
        vec![Some(A.to_owned()), Some(B.to_owned())],
        vec![Some(B.to_owned()), Some(A.to_owned())],
    ];
    assert_eq!(routes(&on), expected);
}

#[tokio::test]
async fn a_sticky_account_keeps_its_proxy() {
    let rig = rig(true, false).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.proxies.mode = ProxyMode::Sticky;
    rig.engine.set_settings(settings).await.unwrap();
    for account in [0, 1, 0, 1] {
        rig.engine.check_one(rig.ids[account]).await.unwrap();
    }
    let first: Vec<_> = routes(&rig).into_iter().map(|r| r[0].clone()).collect();
    assert_eq!(first, [A, B, A, B].map(|url| Some(url.to_owned())));
}

#[tokio::test]
async fn a_dead_proxy_is_passed_over_and_said_once() {
    let rig = rig(true, false).await;
    let mut events = rig.engine.events();
    rig.api.dead_proxies.lock().unwrap().insert(A.to_owned());
    for _ in 0..3 {
        let health = rig.engine.check_one(rig.ids[0]).await.unwrap();
        assert_eq!(health, SessionHealth::Healthy);
    }
    // Known dead, it is tried last.
    assert_eq!(routes(&rig)[2][0].as_deref(), Some(B));
    let said: Vec<String> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| match event {
            Event::Notice { message, .. } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["The proxy a.example:1 could not be used."]);
}

#[tokio::test]
async fn without_the_fallback_no_check_goes_direct() {
    let dead = [A, B].map(str::to_owned);
    for direct in [false, true] {
        let rig = rig(true, direct).await;
        rig.api.dead_proxies.lock().unwrap().extend(dead.clone());
        let checked = rig.engine.check_one(rig.ids[0]).await;
        let route = routes(&rig).pop().unwrap();
        assert_eq!(route.contains(&None), direct);
        assert_eq!(checked.is_ok(), direct, "{checked:?}");
        let calls = rig.api.calls.lock().unwrap();
        assert_eq!(calls.contains(&"validate"), direct);
    }
}

#[tokio::test]
async fn a_bad_list_is_refused_without_quoting_it() {
    let rig = rig(true, false).await;
    let bad = SecretString::from("FAKE-PASS without a port");
    let error = rig.engine.set_proxies(Some(bad)).await.unwrap_err();
    let shown = format!("{error} {error:?} {}", error.explain().message);
    assert!(!shown.contains("FAKE"), "{shown}");
    assert_eq!(rig.engine.proxy_count().unwrap(), 2);
    let data = rig.engine.store.read(Clone::clone).unwrap();
    assert!(!format!("{data:?}").contains("FAKE-PASS"));
    rig.engine.set_proxies(None).await.unwrap();
    assert_eq!(rig.engine.proxy_count().unwrap(), 0);
}

async fn webshare_rig(direct: bool, key: bool) -> Rig {
    let rig = Rig::new(2).await;
    *rig.api.webshare.lock().unwrap() = Some(WebShareConfig {
        username: "fakeuser".to_owned(),
        password: SecretString::from("FAKE-PROXY-PASS"),
        countries: vec!["gb".to_owned(), "us".to_owned()],
    });
    if key {
        rig.engine
            .set_webshare_key(Some(SecretString::from("FAKE-WEBSHARE-KEY")))
            .await
            .unwrap();
    }
    let mut settings = rig.engine.settings().unwrap();
    settings.proxies.enabled = true;
    settings.proxies.notice_accepted = true;
    settings.proxies.source = ProxySource::WebShare;
    settings.proxies.allow_direct_fallback = direct;
    rig.engine.set_settings(settings).await.unwrap();
    rig
}

#[tokio::test]
async fn webshare_is_off_without_a_key_or_when_proxies_are_off() {
    // No key: the check goes directly, as with an empty list.
    let no_key = webshare_rig(false, false).await;
    no_key.engine.check_one(no_key.ids[0]).await.unwrap();
    assert!(routes(&no_key).is_empty());
    assert_eq!(no_key.count("webshare_config"), 0);

    // With a key but the master switch off, nothing is asked of WebShare.
    let off = webshare_rig(false, true).await;
    let mut settings = off.engine.settings().unwrap();
    settings.proxies.enabled = false;
    off.engine.set_settings(settings).await.unwrap();
    off.engine.check_one(off.ids[0]).await.unwrap();
    assert!(routes(&off).is_empty());
    assert_eq!(off.count("webshare_config"), 0);
}

#[tokio::test]
async fn a_webshare_check_uses_a_loopback_relay_and_reads_the_config_once() {
    let rig = webshare_rig(false, true).await;
    for _ in 0..2 {
        assert_eq!(
            rig.engine.check_one(rig.ids[0]).await.unwrap(),
            SessionHealth::Healthy
        );
    }
    let seen = routes(&rig);
    assert_eq!(seen.len(), 2);
    for route in &seen {
        let proxy = route[0].as_deref().unwrap();
        assert!(proxy.starts_with("http://127.0.0.1:"), "{proxy}");
        assert!(
            !proxy.contains("FAKE-PROXY-PASS") && !proxy.contains("fakeuser"),
            "{proxy}"
        );
        assert!(!route.contains(&None));
    }
    assert_eq!(rig.count("webshare_config"), 1);
    let data = rig.engine.store.read(Clone::clone).unwrap();
    let shown = format!("{data:?}");
    assert!(!shown.contains("FAKE-WEBSHARE-KEY") && !shown.contains("FAKE-PROXY-PASS"));
}

#[tokio::test]
async fn a_refused_webshare_key_fails_unless_direct_fallback_is_allowed() {
    for direct in [false, true] {
        let rig = webshare_rig(direct, true).await;
        *rig.api.webshare.lock().unwrap() = None;
        let mut events = rig.engine.events();
        let checked = rig.engine.check_one(rig.ids[0]).await;
        assert_eq!(checked.is_ok(), direct, "{checked:?}");
        let said: Vec<String> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                Event::Notice { message, .. } => Some(message),
                _ => None,
            })
            .collect();
        assert_eq!(said.len(), usize::from(!direct), "{said:?}");
        assert!(
            said.iter()
                .all(|m| m.contains("API key") && !m.contains("FAKE")),
            "{said:?}"
        );
        let calls = rig.api.calls.lock().unwrap();
        assert_eq!(calls.contains(&"validate"), direct);
        assert!(routes(&rig).is_empty());
    }
}

#[tokio::test]
async fn a_webshare_country_with_no_addresses_is_refused() {
    let rig = webshare_rig(false, true).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.proxies.webshare_country = "zz".to_owned();
    rig.engine.set_settings(settings).await.unwrap();
    assert!(rig.engine.check_one(rig.ids[0]).await.is_err());
    assert!(routes(&rig).is_empty());
}

#[tokio::test]
async fn a_webshare_key_is_validated_and_round_trips_through_the_vault() {
    let rig = Rig::new(1).await;
    assert!(!rig.engine.has_webshare_key().unwrap());
    assert!(
        rig.engine
            .set_webshare_key(Some(SecretString::from("has space")))
            .await
            .is_err()
    );
    rig.engine
        .set_webshare_key(Some(SecretString::from("FAKE-WEBSHARE-KEY")))
        .await
        .unwrap();
    assert!(rig.engine.has_webshare_key().unwrap());
    let data = rig.engine.store.read(Clone::clone).unwrap();
    let stored = data.secrets.webshare_api_key.clone().unwrap();
    assert_eq!(stored.expose(), "FAKE-WEBSHARE-KEY");
    let shown = format!("{data:?}");
    assert!(!shown.contains("FAKE-WEBSHARE-KEY"));
    rig.engine.set_webshare_key(None).await.unwrap();
    assert!(!rig.engine.has_webshare_key().unwrap());
}
