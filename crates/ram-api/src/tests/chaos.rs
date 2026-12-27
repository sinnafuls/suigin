//! A server that drips, floods, hangs up, redirects and answers nonsense.

use std::time::{Duration, Instant};

use ram_core::error::{ApiError, NetworkFailure};
use ram_core::traits::AuthApi;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::common::*;

/// Answers every connection with `reply` and then `drip`, one byte every 20 ms,
/// before closing. The channel yields one item per request.
async fn raw_server(reply: &'static str, drip: usize) -> (String, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (seen, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let _ = seen.send(read_head(&mut stream).await);
                let _ = stream.write_all(reply.as_bytes()).await;
                for _ in 0..drip {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    if stream.write_all(b" ").await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (url, requests)
}

async fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut buffer = [0; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => head.extend_from_slice(&buffer[..read]),
        }
    }
    String::from_utf8_lossy(&head).into_owned()
}

#[tokio::test]
async fn a_body_that_drips_is_cut_off_by_the_overall_timeout() {
    let (url, _requests) =
        raw_server("HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n", 500).await;
    let (client, _) = client_at(url, Duration::from_millis(300));
    let start = Instant::now();

    let error = client.validate(&COOKIE.into()).await.unwrap_err();

    assert_eq!(error, ApiError::Network(NetworkFailure::Timeout));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_hang_up_is_retried_once_for_a_read() {
    let (url, mut requests) = raw_server("", 0).await;
    let (client, _) = client_at(url, Duration::from_secs(5));

    let error = client.validate(&COOKIE.into()).await.unwrap_err();

    assert!(matches!(error, ApiError::Network(_)), "{error:?}");
    let mut count = 0;
    while requests.try_recv().is_ok() {
        count += 1;
    }
    assert_eq!(count, 2);
}

#[tokio::test]
async fn a_body_cut_short_is_an_error_not_a_partial_answer() {
    let reply = "HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{\"id\":1,\"name\":\"fake\"";
    let (url, _requests) = raw_server(reply, 0).await;
    let (client, _) = client_at(url, Duration::from_secs(5));

    let error = client.validate(&COOKIE.into()).await.unwrap_err();

    assert_eq!(error, ApiError::Network(NetworkFailure::Interrupted));
}

#[tokio::test]
async fn html_and_wrong_types_are_malformed_and_never_repeat_the_cookie() {
    for body in [
        "<html><body>FAKE-COOKIE-1</body></html>",
        r#"{"id":"one","name":1,"displayName":[]}"#,
        r#"{"id":-1,"name":"x","displayName":"x"}"#,
        "[]",
        "null",
        "",
    ] {
        let (server, client, _) = start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;

        let error = client.validate(&COOKIE.into()).await.unwrap_err();

        assert!(
            matches!(error, ApiError::Malformed { .. }),
            "{body}: {error:?}"
        );
        assert!(!format!("{error:?} {error}").contains("FAKE-COOKIE"));
    }
}

#[tokio::test]
async fn a_redirect_to_another_host_is_not_followed() {
    let elsewhere = MockServer::start().await;
    let (server, client, _) = start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/steal", elsewhere.uri()).as_str()),
        )
        .mount(&server)
        .await;

    let error = client.validate(&COOKIE.into()).await.unwrap_err();

    assert!(
        matches!(error, ApiError::Unexpected { status: 302, .. }),
        "{error:?}"
    );
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_rate_limit_header_of_any_shape_is_still_a_rate_limit() {
    for (header, wait) in [
        ("12", Some(Duration::from_secs(12))),
        ("12, 100;w=60", Some(Duration::from_secs(12))),
        ("Wed, 21 Oct 2026 07:28:00 GMT", None),
        ("-1", None),
        ("", None),
    ] {
        let (server, client, _) = start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", header))
            .mount(&server)
            .await;

        let error = client.validate(&COOKIE.into()).await.unwrap_err();

        let expected = ApiError::RateLimited { retry_after: wait };
        assert_eq!(error, expected, "{header:?}");
    }
}
