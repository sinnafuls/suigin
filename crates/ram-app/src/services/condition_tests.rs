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
