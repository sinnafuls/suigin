//! Session checks through proxies, against the fake API.

use ram_core::settings::ProxyMode;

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
