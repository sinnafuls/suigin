use serde_json::json;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const ADDRESS: &str = "https://lookup.example/json/<ip>?f=1";

async fn service(reply: ResponseTemplate) -> (MockServer, Lookup) {
    let server = MockServer::start().await;
    Mock::given(any()).respond_with(reply).mount(&server).await;
    let lookup = Lookup {
        test_origin: Some(Url::parse(&server.uri()).unwrap()),
    };
    (server, lookup)
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

#[tokio::test]
async fn only_the_address_is_sent() {
    let reply = ResponseTemplate::new(200).set_body_json(json!({"city": "Ashburn"}));
    let (server, lookup) = service(reply).await;
    let found = lookup.place(ADDRESS, ip("8.8.4.4")).await;
    assert!(matches!(found, Answer::Found(_)));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), "/json/8.8.4.4");
    assert_eq!(requests[0].url.query(), Some("f=1"));
    assert!(requests[0].body.is_empty());
    let mut names: Vec<_> = requests[0].headers.keys().map(|n| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["accept", "host"]);
}

#[tokio::test]
async fn private_loopback_and_link_local_addresses_are_not_looked_up() {
    let (server, lookup) = service(ResponseTemplate::new(200).set_body_json(json!({}))).await;
    for address in [
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "127.0.0.1",
        "169.254.1.1",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "fe80::1",
        "fd00::1",
        "::ffff:10.0.0.1",
    ] {
        let got = lookup.place(ADDRESS, ip(address)).await;
        assert_eq!(got, Answer::Unknown, "{address}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_address_that_is_not_https_with_a_place_for_the_ip_sends_nothing() {
    let (server, lookup) = service(ResponseTemplate::new(200).set_body_json(json!({}))).await;
    for address in [
        "",
        "http://lookup.example/<ip>",
        "https://lookup.example/json",
    ] {
        let got = lookup.place(address, ip("8.8.4.4")).await;
        assert_eq!(got, Answer::Unknown, "{address}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn bad_replies_are_unknown_and_redirects_are_not_followed() {
    let large = format!(r#"{{"city":"{}"}}"#, "a".repeat(LARGEST_REPLY));
    let cases = [
        (ResponseTemplate::new(500), Answer::Unknown),
        (ResponseTemplate::new(429), Answer::Limited),
        (
            ResponseTemplate::new(302).insert_header("location", "/elsewhere"),
            Answer::Unknown,
        ),
        (
            ResponseTemplate::new(200).set_body_string("<html>"),
            Answer::Unknown,
        ),
        (
            ResponseTemplate::new(200).set_body_string("[1]"),
            Answer::Unknown,
        ),
        (
            ResponseTemplate::new(200).set_body_string(large),
            Answer::Unknown,
        ),
    ];
    for (reply, expected) in cases {
        let (server, lookup) = service(reply).await;
        assert_eq!(lookup.place(ADDRESS, ip("8.8.4.4")).await, expected);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }
}

#[test]
fn places_are_written_as_the_format_says() {
    let place = |value: Value| value.as_object().unwrap().clone();
    let full = place(json!({"city": "Ashburn", "countryCode": "US", "lat": 39, "x": []}));
    for (format, expected) in [
        ("<city>, <countryCode>", "Ashburn, US"),
        ("<city> (<lat>)", "Ashburn (39)"),
        ("<city>, <nothing>", "Ashburn, ?"),
        ("<nothing>, <x>", "Unknown"),
        ("", "Unknown"),
        ("<city", "Unknown"),
    ] {
        assert_eq!(words(format, &full), expected, "{format}");
    }
    let long = place(json!({"city": format!("a\n{}", "b".repeat(200))}));
    assert_eq!(words("<city>", &long).len(), LONGEST_PLACE);
}
