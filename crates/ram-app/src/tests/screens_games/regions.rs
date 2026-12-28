//! "Show regions" on the server list.

use std::net::IpAddr;

use reqwest::Url;
use serde_json::json;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

/// The lookup service, on a runtime of its own so that the app's paused clock
/// does not matter to it.
struct Service {
    server: MockServer,
    runtime: Runtime,
}

impl Service {
    fn new(reply: ResponseTemplate) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let server = runtime.block_on(async {
            let server = MockServer::start().await;
            Mock::given(any()).respond_with(reply).mount(&server).await;
            server
        });
        Self { server, runtime }
    }

    fn paths(&self) -> Vec<String> {
        let requests = self.runtime.block_on(self.server.received_requests());
        let mut paths: Vec<_> = requests
            .unwrap()
            .iter()
            .map(|r| r.url.path().to_owned())
            .collect();
        paths.sort_unstable();
        paths
    }
}

fn named() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"city": "Ashburn", "countryCode": "US"}))
}

fn address(rig: &Rig, n: u32, ip: &str) {
    let ip: IpAddr = ip.parse().unwrap();
    rig.api
        .addresses
        .lock()
        .unwrap()
        .insert(server(n, 0).job, ip);
}

/// The server list of a game, with regions turned on.
fn ready(service: &Service) -> Rig {
    let (mut rig, _) = rig();
    address(&rig, 1, "8.8.4.4");
    address(&rig, 2, "10.1.2.3");
    address(&rig, 3, "8.8.8.8");
    let app = rig.app();
    app.games.regions.lookup.test_origin = Some(Url::parse(&service.server.uri()).unwrap());
    app.editing.regions.lookup_address = "https://lookup.example/<ip>".to_owned();
    app.commit_settings();
    app.toggle_risky(Risk::Regions, true);
    app.accept_risk();
    let id = app.accounts[0].id;
    app.games.join_as(vec![id]);
    rig.settle();
    open_game(&mut rig, GameTab::Servers);
    rig
}

fn finished(rig: &mut Rig) {
    rig.wait(|app| !app.games.regions.running());
}

#[test]
fn regions_are_off_until_the_notice_is_accepted() {
    let (mut rig, _) = rig();
    open_game(&mut rig, GameTab::Servers);
    assert!(!rig.shows("Show regions"));
    rig.app().toggle_risky(Risk::Regions, true);
    rig.settle();
    assert!(rig.shows("is sent to the lookup service"));
    assert!(!rig.app().settings.regions.on());
    rig.app().dialog = None;
    rig.turn();
    assert!(!rig.shows("Show regions"));
}

#[test]
fn imported_settings_never_turn_regions_on() {
    let mut settings = ram_core::settings::Settings::default();
    settings.regions.enabled = true;
    settings.regions.notice_accepted = true;
    crate::app::leave_risky_off(&mut settings);
    assert!(!settings.regions.enabled);
    assert!(!settings.regions.notice_accepted);
}

#[test]
fn only_a_press_asks_and_each_public_address_is_looked_up_once() {
    let service = Service::new(named());
    let mut rig = ready(&service);
    rig.advance(Duration::from_secs(600));
    assert_eq!(rig.count("probe_server"), 0);
    assert!(service.paths().is_empty());

    rig.click("Show regions");
    finished(&mut rig);
    assert_eq!(rig.count("probe_server"), 3);
    assert_eq!(rig.api.probing.lock().unwrap().1, 2);
    // Not the private one.
    assert_eq!(service.paths(), ["/8.8.4.4", "/8.8.8.8"]);
    let painted = rig.painted();
    assert_eq!(painted.matches("Ashburn, US").count(), 2, "{painted}");
    assert_eq!(painted.matches("Unknown").count(), 1, "{painted}");

    // Only the server without a place is asked about again, and a known
    // address is not looked up again.
    address(&rig, 2, "8.8.4.4");
    rig.click("Show regions");
    finished(&mut rig);
    assert_eq!(rig.count("probe_server"), 4);
    assert_eq!(service.paths().len(), 2);
}

#[test]
fn leaving_the_page_or_the_game_stops_asking() {
    let slow = named().set_delay(Duration::from_secs(30));
    let leave: [fn(&mut App); 2] = [
        |app| app.open_page(Page::Accounts),
        |app| app.show_game(PlaceId(7002), GameTab::Servers),
    ];
    for leave in leave {
        let service = Service::new(slow.clone());
        let mut rig = ready(&service);
        // All public, so that each one waits for the service.
        address(&rig, 2, "1.1.1.1");
        rig.click("Show regions");
        rig.wait(|app| app.games.regions.running());
        leave(rig.app());
        assert!(!rig.app().games.regions.running());
        for _ in 0..20 {
            rig.turn();
        }
        // Two were in flight; the third was never started.
        assert_eq!(rig.count("probe_server"), 2);
    }
}

#[test]
fn a_rate_limit_stops_the_run_and_says_so() {
    let service = Service::new(named());
    let mut rig = ready(&service);
    rig.api
        .fail_next(ApiError::RateLimited { retry_after: None });
    rig.click("Show regions");
    finished(&mut rig);
    assert!(rig.shows("Roblox limits requests, so the rest were not asked."));
    let asked = rig.count("probe_server");
    assert!(asked <= 2, "{asked}");
    // Roblox asked for quiet.
    rig.click("Show regions");
    assert_eq!(rig.count("probe_server"), asked);

    let service = Service::new(ResponseTemplate::new(429));
    let mut rig = ready(&service);
    rig.click("Show regions");
    finished(&mut rig);
    assert!(rig.shows("The lookup service limits requests"));
    assert!(service.paths().len() <= 2);
}
