use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

#[tokio::test]
async fn only_a_short_plain_answer_is_taken() {
    let long = format!(r#"{{"met":true,"pad":"{}"}}"#, "x".repeat(MOST_REPLY));
    let cases = [
        (200, r#"{"met":true}"#, Some(true)),
        (200, r#"{"met":false}"#, Some(false)),
        (200, r#"{"met":"yes"}"#, None),
        (200, "not json", None),
        (200, long.as_str(), None),
        (500, r#"{"met":true}"#, None),
        (307, r#"{"met":true}"#, None),
    ];
    for (code, reply, expected) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(code)
                    .insert_header("location", "/elsewhere")
                    .set_body_string(reply),
            )
            .mount(&server)
            .await;
        let completion = Completion {
            answers: Some(vec!["93.184.215.14".parse().unwrap()]),
            test_origin: Some(Url::parse(&server.uri()).unwrap()),
            limit: None,
        };
        let address = "https://hooks.example.com/met/FAKE".into();
        let got = completion.condition(&address, "{}").await;
        assert_eq!(got, expected, "{code} {reply}");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn an_error_report_goes_only_to_an_https_address_on_the_internet() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    for (address, resolves_to) in [
        ("http://reports.example/FAKE", "93.184.215.14"),
        ("https://reports.example/FAKE", "127.0.0.1"),
        ("https://reports.example/FAKE", "192.168.1.5"),
        ("https://user:FAKE@reports.example/", "93.184.215.14"),
        ("https://10.0.0.1/FAKE", "93.184.215.14"),
    ] {
        let completion = Completion {
            // An address written as numbers is not resolved.
            answers: Some(vec![resolves_to.parse().unwrap()]),
            test_origin: Some(Url::parse(&server.uri()).unwrap()),
            limit: None,
        };
        let got = completion.report(&address.into(), None, "{}").await;
        assert_eq!(got, Delivery::Refused, "{address} {resolves_to}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_error_report_is_posted_once_with_its_token() {
    for (code, expected) in [
        (200, Delivery::Sent),
        (500, Delivery::Retry),
        (429, Delivery::Retry),
        (401, Delivery::Refused),
        (307, Delivery::Refused),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(code).insert_header("location", "/elsewhere"))
            .mount(&server)
            .await;
        let completion = Completion {
            answers: Some(vec!["93.184.215.14".parse().unwrap()]),
            test_origin: Some(Url::parse(&server.uri()).unwrap()),
            limit: None,
        };
        let address = "https://reports.example/FAKE".into();
        let token = "FAKE-SERVICE-TOKEN".into();
        let got = completion.report(&address, Some(&token), "{}").await;
        assert_eq!(got, expected, "{code}");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1, "{code}");
        assert_eq!(
            requests[0].headers["authorization"],
            "Bearer FAKE-SERVICE-TOKEN"
        );
    }
}
