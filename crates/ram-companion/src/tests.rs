//! Each transport against a server on the loopback address.

use std::sync::Mutex;

use futures_util::{SinkExt, StreamExt};
use ram_core::remote::Status;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const TOKEN: &str = "FAKE-REMOTE-TOKEN";

/// Answers every command with `ok` and remembers its id.
#[derive(Default)]
struct Echo(Mutex<Vec<String>>);

#[async_trait]
impl Handler for Echo {
    async fn handle(&self, command: Command) -> Reply {
        self.0.lock().unwrap().push(command.command_id.clone());
        Reply {
            command_id: command.command_id,
            status: Status::Ok,
            detail: Value::Null,
        }
    }
}

fn server(endpoint: &str, transport: RemoteTransport) -> Server {
    Server::new(
        endpoint,
        transport,
        SecretString::new(TOKEN.into()),
        "1.0.0",
    )
    .unwrap()
}

#[test]
fn only_tls_or_loopback_addresses_are_used() {
    for (address, usable) in [
        ("https://remote.example/api", true),
        ("wss://remote.example", true),
        ("http://127.0.0.1:8000", true),
        ("ws://[::1]:8000", true),
        ("http://localhost", true),
        ("http://remote.example", false),
        ("ws://192.168.1.4", false),
        ("http://127.0.0.1.example", false),
        ("ftp://remote.example", false),
        ("https://user:pw@remote.example", false),
        ("https://remote.example/?token=1", false),
        ("remote.example", false),
        ("", false),
    ] {
        assert_eq!(check_endpoint(address).is_ok(), usable, "{address}");
    }
}

#[test]
fn a_command_id_cannot_leave_its_place_in_the_address() {
    let base = check_endpoint("https://remote.example/api/").unwrap();
    let url = address(&base, &["commands", "../../x?y", "result"], false).unwrap();
    assert_eq!(url.path(), "/api/commands/..%2F..%2Fx%3Fy/result");
}

#[test]
fn delays_double_up_to_a_minute() {
    let seconds: Vec<u64> = (1..=9).map(|n| delay(n).as_secs()).collect();
    assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
}

#[tokio::test]
async fn long_poll_beats_pulls_and_posts_the_result() {
    let mock = MockServer::start().await;
    let ok = ResponseTemplate::new(200);
    Mock::given(method("POST"))
        .and(path("/clients/heartbeat"))
        .and(header(http::TOKEN_HEADER, TOKEN))
        .respond_with(ok.clone())
        .expect(1..)
        .mount(&mock)
        .await;
    Mock::given(method("GET"))
        .and(path("/commands/pull"))
        .and(query_param("wait", "25"))
        .and(header(http::TOKEN_HEADER, TOKEN))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "command_id": "c-1", "action": "get_status" })),
        )
        .mount(&mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/commands/c-1/result"))
        .and(header(http::TOKEN_HEADER, TOKEN))
        .respond_with(ok)
        .expect(1)
        .mount(&mock)
        .await;
    let server = server(&mock.uri(), RemoteTransport::LongPoll);
    let mut channel = server.connect().await.unwrap();
    let command = channel.next().await.unwrap();
    let reply = Echo::default().handle(command).await;
    channel.reply(&reply).await.unwrap();
    let posted = mock.received_requests().await.unwrap();
    let sent: Value = serde_json::from_slice(&posted.last().unwrap().body).unwrap();
    assert_eq!(sent["command_id"], "c-1");
    assert_eq!(sent["status"], "ok");
}

#[tokio::test]
async fn long_poll_stops_on_a_refused_token_without_a_second_try() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&mock)
        .await;
    let states = Mutex::new(Vec::new());
    let server = server(&mock.uri(), RemoteTransport::LongPoll);
    run(&server, &Echo::default(), |s| {
        states.lock().unwrap().push(s)
    })
    .await;
    assert_eq!(
        *states.lock().unwrap(),
        [State::Connecting, State::Stopped(ChannelError::Refused)]
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let elsewhere = MockServer::start().await;
    let mock = MockServer::start().await;
    let to = format!("{}/steal", elsewhere.uri());
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(307).insert_header("location", to.as_str()))
        .mount(&mock)
        .await;
    let server = server(&mock.uri(), RemoteTransport::LongPoll);
    assert_eq!(server.connect().await.err(), Some(ChannelError::Protocol));
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

struct Never(Mutex<u32>);

#[async_trait]
impl Connect for Never {
    async fn connect(&self) -> Result<Box<dyn CommandChannel>, ChannelError> {
        *self.0.lock().unwrap() += 1;
        Err(ChannelError::Unreachable)
    }
}

#[tokio::test(start_paused = true)]
async fn an_unreachable_server_is_tried_a_bounded_number_of_times() {
    let never = Never(Mutex::new(0));
    let started = Instant::now();
    run(&never, &Echo::default(), |_| {}).await;
    assert_eq!(*never.0.lock().unwrap(), MOST_FAILURES);
    assert_eq!(
        started.elapsed().as_secs(),
        1 + 2 + 4 + 8 + 16 + 32 + 60 * 3
    );
}

/// A web socket server that plays `script`: what to send after each message it
/// hears. Returns the address and, at the end, what it heard.
async fn socket_server(
    opening: Option<&'static str>,
    script: Vec<Vec<&'static str>>,
) -> (String, tokio::task::JoinHandle<(String, Vec<String>)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let asked = std::sync::Arc::new(Mutex::new(String::new()));
        let seen = asked.clone();
        #[allow(clippy::result_large_err)]
        let look = move |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                         response| {
            *seen.lock().unwrap() = request.uri().to_string();
            Ok(response)
        };
        let mut socket = tokio_tungstenite::accept_hdr_async(stream, look)
            .await
            .unwrap();
        if let Some(opening) = opening {
            socket.send(Message::text(opening)).await.unwrap();
        }
        let mut heard = Vec::new();
        for answers in script {
            loop {
                match socket.next().await {
                    Some(Ok(Message::Text(text))) => {
                        heard.push(text.to_string());
                        break;
                    }
                    Some(Ok(_)) => {}
                    _ => return (asked.lock().unwrap().clone(), heard),
                }
            }
            for answer in answers {
                socket.send(Message::text(answer)).await.unwrap();
            }
        }
        (asked.lock().unwrap().clone(), heard)
    });
    (endpoint, task)
}

#[tokio::test]
async fn the_raw_socket_authenticates_first_and_answers_a_command() {
    let (endpoint, heard) = socket_server(
        None,
        vec![
            vec![
                r#"{"type":"authenticated"}"#,
                r#"{"type":"command","command_id":"c-2","action":"get_status"}"#,
            ],
            vec![],
        ],
    )
    .await;
    let server = server(&endpoint, RemoteTransport::WebSocket);
    let mut channel = server.connect().await.unwrap();
    let command = channel.next().await.unwrap();
    let reply = Echo::default().handle(command).await;
    channel.reply(&reply).await.unwrap();
    let (asked, heard) = heard.await.unwrap();
    assert_eq!(asked, "/ws/realtime");
    let first: Value = serde_json::from_str(&heard[0]).unwrap();
    assert_eq!(first, json!({ "type": "authenticate", "token": TOKEN }));
    let second: Value = serde_json::from_str(&heard[1]).unwrap();
    assert_eq!(second["type"], "result");
    assert_eq!(second["command_id"], "c-2");
}

#[tokio::test]
async fn socket_io_connects_answers_pings_and_acknowledges() {
    let (endpoint, heard) = socket_server(
        Some(r#"0{"sid":"a","pingInterval":25000}"#),
        vec![
            vec![r#"40{"sid":"b"}"#, "2"],
            vec![r#"42["web_actions",{"command_id":"c-3","action":"get_status"}]"#],
            vec![],
        ],
    )
    .await;
    let server = server(&endpoint, RemoteTransport::SocketIo);
    let mut channel = server.connect().await.unwrap();
    let command = channel.next().await.unwrap();
    let reply = Echo::default().handle(command).await;
    channel.reply(&reply).await.unwrap();
    let (asked, heard) = heard.await.unwrap();
    assert_eq!(asked, "/socket.io/?EIO=4&transport=websocket");
    assert_eq!(heard[0], format!(r#"40{{"token":"{TOKEN}"}}"#));
    assert_eq!(heard[1], "3");
    assert!(
        heard[2].starts_with(r#"42["client_action_ack",{"#),
        "{}",
        heard[2]
    );
    assert!(heard[2].contains(r#""command_id":"c-3""#));
}

#[tokio::test]
async fn a_socket_server_can_refuse_or_skip_authentication() {
    let early = r#"{"type":"command","command_id":"c","action":"get_status"}"#;
    for (opening, answers, transport, expected) in [
        (
            None,
            vec![r#"{"type":"unauthorized"}"#],
            RemoteTransport::WebSocket,
            ChannelError::Refused,
        ),
        (
            None,
            vec![early],
            RemoteTransport::WebSocket,
            ChannelError::Protocol,
        ),
        (
            Some("0{}"),
            vec![r#"44{"message":"no"}"#],
            RemoteTransport::SocketIo,
            ChannelError::Refused,
        ),
    ] {
        let (endpoint, _heard) = socket_server(opening, vec![answers]).await;
        let found = server(&endpoint, transport).connect().await.err();
        assert_eq!(found, Some(expected), "{transport:?}");
    }
}

/// The TLS client is built and tried; a server that speaks none fails it.
#[tokio::test]
async fn a_secure_socket_never_falls_back_to_plain() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("wss://{}", listener.local_addr().unwrap());
    let heard = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut first = [0; 1];
        tokio::io::AsyncReadExt::read_exact(&mut stream, &mut first)
            .await
            .unwrap();
        first[0]
    });
    let found = server(&endpoint, RemoteTransport::WebSocket)
        .connect()
        .await;
    assert_eq!(found.err(), Some(ChannelError::Unreachable));
    // A TLS handshake record, not an HTTP request.
    assert_eq!(heard.await.unwrap(), 0x16);
}
