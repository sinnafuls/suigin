//! The Remote settings page.

use ram_core::settings::RemoteScope;

use super::*;

const ENDPOINT: &str = "https://remote.example";

fn page() -> Rig {
    let mut rig = Rig::new();
    rig.app().open_settings(Tab::Remote);
    rig.settle();
    rig
}

#[test]
fn the_channel_is_on_only_for_the_address_the_notice_showed() {
    let mut rig = page();
    assert!(!rig.app().settings.remote.on());
    rig.app().editing.remote.endpoint = ENDPOINT.to_owned();
    rig.app().commit_settings();
    rig.app().toggle_risky(Risk::Remote, true);
    rig.settle();
    assert!(rig.shows(ENDPOINT));
    assert!(rig.shows("Whoever controls the server"));
    assert!(!rig.app().settings.remote.on());

    rig.app().accept_risk();
    rig.settle();
    assert!(rig.app().settings.remote.on());
    rig.app().editing.remote.endpoint = "https://other.example".to_owned();
    rig.app().commit_settings();
    assert!(!rig.app().settings.remote.on());
}

#[test]
fn scripts_cookies_and_power_each_have_their_own_notice() {
    let mut rig = page();
    for (risk, words) in [
        (
            Risk::RemoteScripts,
            "A script runs signed in as your account.",
        ),
        (Risk::RemoteCookies, "A cookie is a full sign-in."),
        (Risk::RemotePower, "Unsaved work in any of them is lost."),
    ] {
        rig.app().toggle_risky(risk, true);
        rig.settle();
        assert!(rig.shows(words), "{words}");
        let remote = &rig.app().settings.remote;
        assert!(!remote.allow_power && remote.scopes.is_empty());
        rig.app().dialog = None;
        rig.settle();
    }
    rig.app().toggle_risky(Risk::RemoteCookies, true);
    rig.app().accept_risk();
    rig.settle();
    let remote = &rig.app().settings.remote;
    assert_eq!(remote.scopes, [RemoteScope::ReadCookies]);
    assert!(!remote.allow_power);
}

#[test]
fn another_server_starts_with_no_permissions() {
    let mut rig = page();
    rig.app().editing.remote.endpoint = ENDPOINT.to_owned();
    rig.app().commit_settings();
    for risk in [Risk::Remote, Risk::RemoteCookies, Risk::RemotePower] {
        rig.app().toggle_risky(risk, true);
        rig.app().accept_risk();
        rig.settle();
    }
    // Off and on again for the same server keeps them.
    rig.app().toggle_risky(Risk::Remote, false);
    rig.app().toggle_risky(Risk::Remote, true);
    rig.app().accept_risk();
    rig.settle();
    assert!(rig.app().settings.remote.allow_power);

    rig.app().editing.remote.endpoint = "https://other.example".to_owned();
    rig.app().commit_settings();
    rig.app().toggle_risky(Risk::Remote, true);
    rig.app().accept_risk();
    rig.settle();
    let remote = &rig.app().settings.remote;
    assert!(remote.on() && !remote.allow_power && remote.scopes.is_empty());
}
