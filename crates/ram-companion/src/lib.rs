//! The remote command channel. It carries commands in and answers out; what a
//! command does is up to the [`Handler`]. See `docs/remote.md`.
//!
//! A server is reached over TLS. Plain `http` and `ws` are only accepted on the
//! loopback address. Redirects are never followed, so the token goes to the
//! address the user accepted and nowhere else.

mod http;
mod socket;
#[cfg(test)]
mod tests;

use std::time::Duration;

use async_trait::async_trait;
use ram_core::SecretString;
use ram_core::remote::{Command, Reply, Status};
use ram_core::settings::RemoteTransport;
use reqwest::Url;
use thiserror::Error;
use tokio::time::Instant;

/// The largest message taken from a server.
pub const LARGEST_MESSAGE: usize = 256 * 1024;
/// How often a server hears that this PC is there.
pub const HEARTBEAT: Duration = Duration::from_secs(18);
/// Failures in a row before the channel stops trying.
pub const MOST_FAILURES: u32 = 10;
const REPEAT_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_DELAY: Duration = Duration::from_secs(60);
/// A connection that lasted this long was not a failure.
const SETTLED: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ChannelError {
    /// The server does not accept the token. Trying again would not help.
    #[error("the server refused the token")]
    Refused,
    #[error("the server could not be reached")]
    Unreachable,
    #[error("the connection was lost")]
    Lost,
    #[error("the server said something that was not understood")]
    Protocol,
}

/// One open connection.
#[async_trait]
pub trait CommandChannel: Send {
    /// Waits for the next command, keeping the connection alive meanwhile.
    async fn next(&mut self) -> Result<Command, ChannelError>;
    async fn reply(&mut self, reply: &Reply) -> Result<(), ChannelError>;
}

/// Does what a command says.
#[async_trait]
pub trait Handler: Send + Sync {
    async fn handle(&self, command: Command) -> Reply;
}

/// Why `endpoint` may not be used, in words for the user.
pub fn check_endpoint(endpoint: &str) -> Result<Url, &'static str> {
    let url = Url::parse(endpoint).map_err(|_| "That is not an address.")?;
    let host = url.host_str().ok_or("The address names no server.")?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = bare == "localhost"
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match url.scheme() {
        "https" | "wss" => {}
        "http" | "ws" if loopback => {}
        _ => return Err("The address must start with https:// or wss://."),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Leave names and passwords out of the address.");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("Leave ? and # out of the address.");
    }
    Ok(url)
}

/// `base` with `segments` added to its path, each escaped, and the scheme
/// turned into the plain web or web socket one.
fn address(base: &Url, segments: &[&str], socket: bool) -> Result<Url, ChannelError> {
    let secure = matches!(base.scheme(), "https" | "wss");
    let scheme = match (socket, secure) {
        (false, false) => "http",
        (false, true) => "https",
        (true, false) => "ws",
        (true, true) => "wss",
    };
    let mut url = base.clone();
    url.set_scheme(scheme)
        .map_err(|()| ChannelError::Protocol)?;
    url.path_segments_mut()
        .map_err(|()| ChannelError::Protocol)?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

/// Where to connect, and with what.
#[derive(Debug)]
pub struct Server {
    url: Url,
    transport: RemoteTransport,
    token: SecretString,
    version: String,
}

impl Server {
    pub fn new(
        endpoint: &str,
        transport: RemoteTransport,
        token: SecretString,
        version: &str,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            url: check_endpoint(endpoint)?,
            transport,
            token,
            version: version.to_owned(),
        })
    }
}

#[async_trait]
pub trait Connect: Send + Sync {
    async fn connect(&self) -> Result<Box<dyn CommandChannel>, ChannelError>;
}

#[async_trait]
impl Connect for Server {
    async fn connect(&self) -> Result<Box<dyn CommandChannel>, ChannelError> {
        Ok(match self.transport {
            RemoteTransport::LongPoll => {
                Box::new(http::LongPoll::connect(&self.url, &self.token, &self.version).await?)
            }
            RemoteTransport::WebSocket => Box::new(
                socket::Socket::connect(&self.url, &self.token, socket::Flavour::Raw).await?,
            ),
            RemoteTransport::SocketIo => Box::new(
                socket::Socket::connect(&self.url, &self.token, socket::Flavour::SocketIo).await?,
            ),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    /// Trying again after a pause.
    Waiting(ChannelError),
    /// Given up, until it is started again.
    Stopped(ChannelError),
}

/// The pause before try number `failures + 1`.
fn delay(failures: u32) -> Duration {
    Duration::from_secs(1 << failures.saturating_sub(1).min(6)).min(LONGEST_DELAY)
}

/// Serves commands until the token is refused or too many tries in a row have
/// failed. Drop the future to stop.
pub async fn run(
    server: &dyn Connect,
    handler: &dyn Handler,
    report: impl Fn(State) + Send + Sync,
) {
    let mut failures = 0;
    loop {
        report(State::Connecting);
        let error = match server.connect().await {
            Ok(mut channel) => {
                report(State::Connected);
                let since = Instant::now();
                let error = serve(channel.as_mut(), handler, &mut failures).await;
                if since.elapsed() >= SETTLED {
                    failures = 0;
                }
                error
            }
            Err(error) => error,
        };
        failures += 1;
        if error == ChannelError::Refused || failures >= MOST_FAILURES {
            tracing::warn!(%error, "the remote channel stopped");
            report(State::Stopped(error));
            return;
        }
        report(State::Waiting(error));
        tokio::time::sleep(delay(failures)).await;
    }
}

async fn serve(
    channel: &mut dyn CommandChannel,
    handler: &dyn Handler,
    failures: &mut u32,
) -> ChannelError {
    loop {
        let command = match channel.next().await {
            Ok(command) => command,
            Err(error) => return error,
        };
        *failures = 0;
        // shortcut: one command at a time, with no heartbeat or ping while it
        // runs; upgrade when a server drops this PC during a long command.
        let reply = handler.handle(command).await;
        if let Err(error) = channel.reply(&reply).await {
            return error;
        }
        // A server that keeps repeating itself is not answered in a tight loop.
        if reply.status == Status::Ignored {
            tokio::time::sleep(REPEAT_PAUSE).await;
        }
    }
}
