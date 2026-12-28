//! The Remote settings page.

use ram_core::settings::RemoteScope;

use super::*;
use crate::services::remote::Report;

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

#[test]
fn a_token_is_only_ever_for_the_address_it_was_saved_for() {
    let mut rig = page();
    rig.app().editing.remote.endpoint = ENDPOINT.to_owned();
    rig.app().commit_settings();
    rig.settle();
    let engine = Arc::clone(&rig.app().engine);
    let token = SecretString::from("FAKE-TOKEN-0123456789");
    rig.runtime
        .block_on(engine.set_remote_token(Some(token), ENDPOINT))
        .unwrap();
    rig.app().toggle_risky(Risk::Remote, true);
    rig.app().accept_risk();
    rig.settle();
    assert!(engine.remote_token(ENDPOINT).unwrap().is_some());

    let other = "https://other.example";
    rig.app().editing.remote.endpoint = other.to_owned();
    rig.app().commit_settings();
    rig.app().toggle_risky(Risk::Remote, true);
    rig.app().accept_risk();
    rig.settle();
    assert!(rig.app().settings.remote.on());
    // What the channel asks for: there is nothing to send to the new address.
    assert!(engine.remote_token(other).unwrap().is_none());
    assert!(rig.shows("No token saved for this address."));

    let token = SecretString::from("FAKE-TOKEN-9876543210");
    rig.runtime
        .block_on(engine.set_remote_token(Some(token), other))
        .unwrap();
    assert!(engine.remote_token(other).unwrap().is_some());
    assert!(engine.remote_token(ENDPOINT).unwrap().is_none());
}

#[test]
fn every_cookie_read_is_said_and_listed() {
    let mut rig = page();
    let folder = tempfile::tempdir().unwrap();
    let logs = folder.path().join("logs");
    std::fs::create_dir(&logs).unwrap();
    let line =
        r#"{"time":"2026-01-02T03:04:05Z","command_id":"1","account":null,"outcome":"requested"}"#;
    std::fs::write(logs.join("remote-cookie-audit.log"), line).unwrap();
    rig.app().services.data_folder = Some(folder.path().to_owned());
    rig.app().on_remote(Report::CookiesRead(1));
    rig.wait(|app| {
        app.services
            .page
            .remote
            .cookie_reads
            .as_ref()
            .is_some_and(|reads| reads.len() == 1)
    });
    rig.settle();
    assert!(rig.shows("read the cookies of 1 account"));
    assert!(rig.shows("2026-01-02 03:04 UTC"));
}
