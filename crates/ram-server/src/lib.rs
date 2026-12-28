//! Local HTTP API and event stream. See `docs/local-api.md`.
//!
//! The server listens on the loopback address only. Every request needs the
//! bearer token and each route needs one scope, both read from the engine on
//! every request.

mod audit;
mod events;
mod legacy;
mod remote;
mod reply;
mod serve;
#[cfg(test)]
mod tests;
mod v1;
mod view;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ram_core::{Explain, Explanation};
use ram_engine::{Engine, EngineError};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinHandle;

pub use remote::{
    Heard, POWER_DELAY_SECONDS, PendingPower, Power, PowerAction, RemoteHandler, Told, WindowsPower,
};
pub use view::{AccountView, LaunchSpec, SessionEntryView, SessionView, TargetView};

/// How to run the server.
#[derive(Clone, Debug)]
pub struct Options {
    /// `settings.api.port`. 0 picks a free port.
    pub port: u16,
    /// Where cookie requests are recorded, such as `logs\api-audit.log`.
    pub audit_log: PathBuf,
    pub limits: Limits,
}

/// Bounds that keep a stuck local client from exhausting the server.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_connections: usize,
    /// Event streams stay open, so they are also counted on their own.
    pub max_event_streams: usize,
    pub max_body: usize,
    /// For the request line and headers.
    pub header_timeout: Duration,
    pub body_timeout: Duration,
    /// How long a client may refuse to take more of a reply.
    pub write_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 32,
            max_event_streams: 8,
            max_body: 64 * 1024,
            header_timeout: Duration::from_secs(10),
            body_timeout: Duration::from_secs(10),
            write_timeout: Duration::from_secs(30),
        }
    }
}

impl Options {
    pub fn new(port: u16, audit_log: PathBuf) -> Self {
        Self {
            port,
            audit_log,
            limits: Limits::default(),
        }
    }
}

#[derive(Debug, Error)]
pub enum StartError {
    #[error("the local API is switched off")]
    Disabled,
    #[error("there is no API token yet")]
    NoToken,
    #[error("port {port} is already in use")]
    PortInUse { port: u16 },
    #[error("the local API could not listen: {0}")]
    Listen(std::io::Error),
    #[error("the audit log could not be opened: {0}")]
    AuditLog(std::io::Error),
    #[error(transparent)]
    Engine(#[from] EngineError),
}

impl Explain for StartError {
    fn explain(&self) -> Explanation {
        let (message, next_step) = match self {
            Self::Disabled => (
                "The local API is switched off.".to_owned(),
                "Turn it on in the settings.",
            ),
            Self::NoToken => (
                "The local API has no token yet.".to_owned(),
                "Make a token in the Local API settings.",
            ),
            Self::PortInUse { port } => (
                format!("Port {port} is already in use."),
                "Close the program that uses it, or pick another port in the settings.",
            ),
            Self::Listen(error) => (
                format!("The local API could not listen: {error}."),
                "Pick another port in the settings.",
            ),
            Self::AuditLog(error) => (
                format!("The API audit log could not be opened: {error}."),
                "Check that you can write to Suigin's log folder.",
            ),
            Self::Engine(error) => return error.explain(),
        };
        Explanation {
            message,
            next_step: next_step.to_owned(),
        }
    }
}

/// What every request sees.
pub(crate) struct Shared {
    pub engine: Arc<Engine>,
    pub port: u16,
    pub limits: Limits,
    pub audit: audit::Audit,
    pub streams: Arc<Semaphore>,
    pub stop: watch::Receiver<bool>,
}

/// A running server. Dropping it stops it too, without waiting.
#[derive(Debug)]
#[must_use = "dropping the handle stops the server"]
pub struct Handle {
    address: SocketAddr,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Handle {
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Stops accepting, ends event streams and waits for open requests.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        if let Err(error) = self.task.await {
            tracing::warn!(%error, "the local API did not stop cleanly");
        }
    }
}

/// Starts serving on `127.0.0.1`. The vault must be unlocked, the API switched
/// on in the settings and a token made. Call inside a tokio runtime.
pub async fn start(engine: Arc<Engine>, options: Options) -> Result<Handle, StartError> {
    if !engine.settings()?.api.enabled {
        return Err(StartError::Disabled);
    }
    if engine.api_token()?.is_none() {
        return Err(StartError::NoToken);
    }
    let port = options.port;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AddrInUse => StartError::PortInUse { port },
            _ => StartError::Listen(error),
        })?;
    let address = listener.local_addr().map_err(StartError::Listen)?;
    let audit = audit::Audit::open(options.audit_log).map_err(StartError::AuditLog)?;
    let (stop, stopped) = watch::channel(false);
    let shared = Arc::new(Shared {
        engine,
        port: address.port(),
        limits: options.limits,
        audit,
        streams: Arc::new(Semaphore::new(options.limits.max_event_streams)),
        stop: stopped,
    });
    let task = tokio::spawn(serve::accept(listener, shared));
    Ok(Handle {
        address,
        stop,
        task,
    })
}
