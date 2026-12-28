//! The two web socket transports.
//!
//! Raw: `<base>/ws/realtime`, JSON objects with a `type`. The first message is
//! `authenticate`; nothing is taken before the server answers `authenticated`.
//!
//! Socket.IO: Engine.IO 4 over a web socket only, default namespace. The token
//! goes in the connect packet. Commands are the events `server_actions` and
//! `web_actions`; answers are `client_action_ack`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use ram_core::SecretString;
use ram_core::remote::{Command, Reply, usable_id};
use reqwest::Url;
use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use crate::{ChannelError, CommandChannel, HEARTBEAT, LARGEST_MESSAGE, address};

const HANDSHAKE: Duration = Duration::from_secs(20);
/// A connection that stays silent this long is gone.
const SILENCE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flavour {
    Raw,
    SocketIo,
}

/// What one message from the server means.
#[derive(Debug, PartialEq)]
pub(crate) enum Heard {
    Accepted,
    Refused,
    Command(Command),
    /// Engine.IO asks for a pong.
    Ping,
    Nothing,
}

fn command(value: Value) -> Result<Heard, ChannelError> {
    let command: Command = serde_json::from_value(value).map_err(|_| ChannelError::Protocol)?;
    if !usable_id(&command.command_id) {
        return Err(ChannelError::Protocol);
    }
    Ok(Heard::Command(command))
}

pub(crate) fn read(flavour: Flavour, text: &str) -> Result<Heard, ChannelError> {
    let parsed = |text: &str| -> Result<Value, ChannelError> {
        serde_json::from_str(text).map_err(|_| ChannelError::Protocol)
    };
    match flavour {
        Flavour::Raw => {
            let value = parsed(text)?;
            match value["type"].as_str() {
                Some("authenticated") => Ok(Heard::Accepted),
                Some("unauthorized") => Ok(Heard::Refused),
                Some("command") => command(value),
                _ => Ok(Heard::Nothing),
            }
        }
        Flavour::SocketIo => {
            if text == "2" {
                return Ok(Heard::Ping);
            }
            if text.starts_with("40") {
                return Ok(Heard::Accepted);
            }
            if text.starts_with("44") {
                return Ok(Heard::Refused);
            }
            if text.starts_with("41") || text == "1" {
                return Err(ChannelError::Lost);
            }
            let Some(event) = text.strip_prefix("42") else {
                return Ok(Heard::Nothing);
            };
            // Digits here ask for a Socket.IO acknowledgement, which the
            // result event replaces.
            let event = event.trim_start_matches(|c: char| c.is_ascii_digit());
            let mut parts = match parsed(event)? {
                Value::Array(parts) if parts.len() >= 2 => parts.into_iter(),
                _ => return Ok(Heard::Nothing),
            };
            match (parts.next().as_ref().and_then(Value::as_str), parts.next()) {
                (Some("server_actions" | "web_actions"), Some(value)) => command(value),
                _ => Ok(Heard::Nothing),
            }
        }
    }
}

fn tls() -> Result<Connector, rustls::Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
}

pub(crate) struct Socket {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    flavour: Flavour,
    ping_at: Instant,
    silent_at: Instant,
}

fn lost(error: Error) -> ChannelError {
    match error {
        Error::Capacity(_) | Error::Protocol(_) | Error::Utf8(_) => ChannelError::Protocol,
        _ => ChannelError::Lost,
    }
}

impl Socket {
    pub async fn connect(
        base: &Url,
        token: &SecretString,
        flavour: Flavour,
    ) -> Result<Self, ChannelError> {
        tokio::time::timeout(HANDSHAKE, Self::handshake(base, token, flavour))
            .await
            .map_err(|_| ChannelError::Unreachable)?
    }

    async fn handshake(
        base: &Url,
        token: &SecretString,
        flavour: Flavour,
    ) -> Result<Self, ChannelError> {
        let url = match flavour {
            Flavour::Raw => address(base, &["ws", "realtime"], true)?,
            Flavour::SocketIo => {
                let mut url = address(base, &["socket.io", ""], true)?;
                url.query_pairs_mut()
                    .append_pair("EIO", "4")
                    .append_pair("transport", "websocket");
                url
            }
        };
        let limits = WebSocketConfig::default()
            .max_message_size(Some(LARGEST_MESSAGE))
            .max_frame_size(Some(LARGEST_MESSAGE));
        // A redirect is an error here; it is not followed.
        let connector = tls().map_err(|_| ChannelError::Unreachable)?;
        let (stream, _) = tokio_tungstenite::connect_async_tls_with_config(
            url.as_str(),
            Some(limits),
            false,
            Some(connector),
        )
        .await
        .map_err(|error| match error {
            Error::Http(response) if matches!(response.status().as_u16(), 401 | 403) => {
                ChannelError::Refused
            }
            _ => ChannelError::Unreachable,
        })?;
        let mut socket = Self {
            stream,
            flavour,
            ping_at: Instant::now() + HEARTBEAT,
            silent_at: Instant::now() + SILENCE,
        };
        match flavour {
            Flavour::Raw => {
                let hello = json!({ "type": "authenticate", "token": token.expose() });
                socket.say(hello.to_string()).await?;
            }
            Flavour::SocketIo => {
                // The server opens with its `0` packet.
                if !socket.text().await?.starts_with('0') {
                    return Err(ChannelError::Protocol);
                }
                let hello = json!({ "token": token.expose() });
                socket.say(format!("40{hello}")).await?;
            }
        }
        loop {
            let text = socket.text().await?;
            match read(flavour, &text)? {
                Heard::Accepted => return Ok(socket),
                Heard::Refused => return Err(ChannelError::Refused),
                Heard::Ping => socket.say("3".to_owned()).await?,
                // No command is taken from a server that has not accepted us.
                Heard::Command(_) => return Err(ChannelError::Protocol),
                Heard::Nothing => {}
            }
        }
    }

    async fn say(&mut self, text: String) -> Result<(), ChannelError> {
        self.stream.send(Message::text(text)).await.map_err(lost)
    }

    /// The next text message, with pings sent and silence noticed.
    async fn text(&mut self) -> Result<String, ChannelError> {
        loop {
            tokio::select! {
                message = self.stream.next() => {
                    let message = message.ok_or(ChannelError::Lost)?.map_err(lost)?;
                    self.silent_at = Instant::now() + SILENCE;
                    match message {
                        Message::Text(text) => return Ok(text.as_str().to_owned()),
                        // 1008 is "policy violation": how a token is refused.
                        Message::Close(Some(frame)) if u16::from(frame.code) == 1008 => {
                            return Err(ChannelError::Refused);
                        }
                        Message::Close(_) => return Err(ChannelError::Lost),
                        _ => {}
                    }
                }
                () = tokio::time::sleep_until(self.ping_at) => {
                    self.ping_at = Instant::now() + HEARTBEAT;
                    self.stream.send(Message::Ping(Vec::new().into())).await.map_err(lost)?;
                }
                () = tokio::time::sleep_until(self.silent_at) => return Err(ChannelError::Lost),
            }
        }
    }
}

#[async_trait]
impl CommandChannel for Socket {
    async fn next(&mut self) -> Result<Command, ChannelError> {
        // Time spent on the last command was not silence.
        self.silent_at = Instant::now() + SILENCE;
        loop {
            let text = self.text().await?;
            match read(self.flavour, &text)? {
                Heard::Command(command) => return Ok(command),
                Heard::Refused => return Err(ChannelError::Refused),
                Heard::Ping => self.say("3".to_owned()).await?,
                Heard::Accepted | Heard::Nothing => {}
            }
        }
    }

    async fn reply(&mut self, reply: &Reply) -> Result<(), ChannelError> {
        let text = match self.flavour {
            Flavour::Raw => {
                let mut value = serde_json::to_value(reply).map_err(|_| ChannelError::Protocol)?;
                value["type"] = "result".into();
                value.to_string()
            }
            Flavour::SocketIo => {
                format!("42{}", json!(["client_action_ack", reply]))
            }
        };
        self.say(text).await
    }
}
