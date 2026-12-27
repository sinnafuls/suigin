//! Nothing secret in the logs or in any error text.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ram_core::error::{ApiError, Explain};
use serde_json::json;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Layer, SubscriberExt};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers};

use super::common::*;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Log {
    type Writer = Log;

    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

/// Everything the client and its HTTP stack log, at every level. The test
/// server is left out: it logs whole requests.
fn capture() -> Log {
    let log = Log::default();
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(log.clone())
        .with_ansi(false)
        // The digits of a timestamp could spell the PIN.
        .without_time()
        .with_filter(tracing_subscriber::filter::filter_fn(|meta| {
            !meta.target().starts_with("wiremock")
        }));
    // Libraries that use `log` are captured too.
    tracing_log::LogTracer::builder()
        .ignore_crate("wiremock")
        .init()
        .unwrap();
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer)).unwrap();
    log
}

/// Echoes what the request carried, as a careless server might.
#[derive(Clone, Copy)]
struct Echo {
    status: u16,
    header: Option<(&'static str, &'static str)>,
}

impl Respond for Echo {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let header_value = |name| header(request, name).unwrap_or_default();
        let cookie = header_value("cookie").trim_start_matches(".ROBLOSECURITY=");
        let text = format!(
            "bad {cookie} {} {} {}",
            header_value("x-csrf-token"),
            request.url.query().unwrap_or_default(),
            String::from_utf8_lossy(&request.body).replace("%40", "@"),
        )
        .replace("privateServerLinkCode=", "link ");
        let response = reply(self.status, json!({ "errors": [{ "message": text }] }));
        match self.header {
            Some((name, value)) => response.append_header(name, value),
            None => response,
        }
    }
}

fn echo(status: u16) -> Echo {
    Echo {
        status,
        header: None,
    }
}

fn echo_with(status: u16, name: &'static str, value: &'static str) -> Echo {
    Echo {
        status,
        header: Some((name, value)),
    }
}

async fn run(url: String, timeout: Duration, errors: &mut Vec<ApiError>) {
    let (client, _) = client_at(url, timeout);
    let outcomes = call_everything(&client).await;
    errors.extend(outcomes.into_iter().filter_map(|(_, error)| error));
}

#[tokio::test]
async fn no_secret_is_ever_logged_or_shown() {
    let log = capture();
    let mut errors = Vec::new();

    let good = MockServer::start().await;
    mount_all_ok(&good).await;
    run(good.uri(), Duration::from_secs(20), &mut errors).await;

    let echoes = [
        echo(400),
        echo(401),
        echo_with(403, "x-csrf-token", "FAKE-CSRF"),
        echo(429),
        echo(500),
        echo_with(403, "rblx-challenge-type", "captcha"),
        echo(200),
        // Rotation, then a failure that shows the cookie that was sent.
        echo_with(500, "set-cookie", ".ROBLOSECURITY=FAKE-COOKIE-2"),
    ];
    for responder in echoes {
        let server = MockServer::start().await;
        Mock::given(matchers::any())
            .respond_with(responder)
            .mount(&server)
            .await;
        run(server.uri(), Duration::from_secs(20), &mut errors).await;
    }

    let slow = MockServer::start().await;
    Mock::given(matchers::any())
        .respond_with(ResponseTemplate::new(500).set_delay(Duration::from_secs(5)))
        .mount(&slow)
        .await;
    run(slow.uri(), Duration::from_millis(50), &mut errors).await;
    // Nothing listens on this port once the listener is gone.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    run(url, Duration::from_millis(100), &mut errors).await;

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("/v1/authentication-ticket/"),
        "nothing captured"
    );
    assert!(log.contains("request failed"));
    assert!(errors.len() > 200, "{}", errors.len());

    let mut shown = log;
    for error in &errors {
        let explained = error.explain();
        shown.push_str(&format!(
            "\n{error} {error:?} {} {}",
            explained.message, explained.next_step
        ));
    }
    for secret in ["FAKE", ".ROBLOSECURITY", "privateServerLinkCode"] {
        let found = shown.lines().find(|line| line.contains(secret));
        assert_eq!(found, None, "{secret}");
    }
    let found = shown.lines().find(|line| has_number(line, "9137"));
    assert_eq!(found, None, "PIN");
}

/// Whether the number stands alone, not as part of a port or a length.
fn has_number(line: &str, number: &str) -> bool {
    line.split(|c: char| !c.is_ascii_digit())
        .any(|digits| digits == number)
}
