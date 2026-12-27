//! Runs the local API as the settings say, and reads its cookie log.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ram_core::{AccountId, Explain, Explanation};
use ram_engine::Engine;
use ram_server::{Handle, Options, StartError};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::watch;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ApiStatus {
    #[default]
    Off,
    Listening(SocketAddr),
    Failed(Explanation),
}

/// The port to serve on, or `None` for off. The number changes to try again.
type Wanted = Option<(u16, u32)>;

/// Dropping it stops the server.
pub(crate) struct ApiServer {
    wanted: watch::Sender<Wanted>,
    attempt: u32,
}

impl ApiServer {
    pub fn new(
        engine: Arc<Engine>,
        runtime: &tokio::runtime::Handle,
        audit_log: PathBuf,
        report: impl Fn(ApiStatus) + Send + 'static,
    ) -> Self {
        let (wanted, watched) = watch::channel(None);
        runtime.spawn(serve(engine, audit_log, watched, report));
        Self { wanted, attempt: 0 }
    }

    /// Starts, moves or stops the server. Nothing happens if nothing changes.
    pub fn set(&self, port: Option<u16>) {
        let wanted = port.map(|port| (port, self.attempt));
        self.wanted
            .send_if_modified(|now| std::mem::replace(now, wanted) != wanted);
    }

    /// Tries again after a failure.
    pub fn retry(&mut self) {
        self.attempt += 1;
        let port = self.wanted.borrow().map(|(port, _)| port);
        self.set(port);
    }
}

async fn serve(
    engine: Arc<Engine>,
    audit_log: PathBuf,
    mut wanted: watch::Receiver<Wanted>,
    report: impl Fn(ApiStatus) + Send,
) {
    let mut running: Option<Handle> = None;
    while wanted.changed().await.is_ok() {
        if let Some(server) = running.take() {
            server.stop().await;
        }
        let next = *wanted.borrow_and_update();
        let status = match next {
            None => ApiStatus::Off,
            Some((port, _)) => match start(&engine, port, audit_log.clone()).await {
                Ok(server) => {
                    let address = server.address();
                    running = Some(server);
                    ApiStatus::Listening(address)
                }
                Err(error) => ApiStatus::Failed(error.explain()),
            },
        };
        report(status);
    }
    if let Some(server) = running {
        server.stop().await;
    }
}

async fn start(engine: &Arc<Engine>, port: u16, audit_log: PathBuf) -> Result<Handle, StartError> {
    // The first time the API is turned on.
    if engine.api_token()?.is_none() {
        engine.renew_api_token().await?;
    }
    ram_server::start(Arc::clone(engine), Options::new(port, audit_log)).await
}

/// One request for a cookie, as the server recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CookieRead {
    pub at: OffsetDateTime,
    pub account: Option<AccountId>,
    pub outcome: String,
}

/// How much of the end of the log is looked at.
const TAIL: u64 = 16 * 1024;

/// The newest `most` entries, newest first. Lines that cannot be read are
/// left out.
pub(crate) fn cookie_reads(log: &Path, most: usize) -> io::Result<Vec<CookieRead>> {
    let mut file = match File::open(log) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let from = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let read = |line: &str| {
        let entry: serde_json::Value = serde_json::from_str(line).ok()?;
        let account = entry["account"].as_str();
        Some(CookieRead {
            at: OffsetDateTime::parse(entry["time"].as_str()?, &Rfc3339).ok()?,
            account: account.and_then(|id| id.parse().ok()).map(AccountId),
            outcome: entry["outcome"].as_str()?.to_owned(),
        })
    };
    Ok(text.lines().rev().filter_map(read).take(most).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_readable_entries_of_the_log_come_first() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("audit.log");
        assert_eq!(cookie_reads(&log, 5).unwrap(), Vec::new());
        let id = uuid::Uuid::from_u128(7);
        let text = format!(
            "{}\nnot json\n{}\n",
            r#"{"time":"2026-01-01T00:00:00Z","account":null,"outcome":"refused"}"#,
            format_args!(r#"{{"time":"2026-01-02T00:00:00Z","account":"{id}","outcome":"given"}}"#),
        );
        std::fs::write(&log, text).unwrap();
        let reads = cookie_reads(&log, 5).unwrap();
        assert_eq!(reads.len(), 2);
        assert_eq!(reads[0].account, Some(AccountId(id)));
        assert_eq!(reads[0].outcome, "given");
        assert_eq!(reads[1].account, None);
        assert_eq!(cookie_reads(&log, 1).unwrap().len(), 1);
    }
}
