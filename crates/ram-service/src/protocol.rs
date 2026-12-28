//! What may be said to the service over its pipe: one JSON request, one answer.
//! Every request carries the install token and a command id.

use std::time::{Duration, Instant};

use ram_core::remote::{Seen, Status, usable_id};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

/// The largest request or answer.
pub const LARGEST: usize = 4096;
/// The least time between two launches.
pub const COOLDOWN: Duration = Duration::from_secs(3);
pub const TOKEN_BYTES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Status,
    StartApp,
    StopApp,
}

/// Not `Debug`: it holds the token.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Hex.
    pub token: String,
    pub command_id: String,
    pub action: Action,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub status: Status,
    pub detail: String,
}

fn answer(status: Status, detail: &str) -> Answer {
    Answer {
        status,
        detail: detail.to_owned(),
    }
}

/// What the service does to the app.
pub trait AppControl {
    fn running(&self) -> Result<bool, &'static str>;
    fn start(&self) -> Result<(), &'static str>;
    fn stop(&self) -> Result<(), &'static str>;
}

pub fn hex(bytes: &[u8]) -> Zeroizing<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digits = bytes.iter().flat_map(|b| [b >> 4, b & 15]);
    Zeroizing::new(digits.map(|d| char::from(DIGITS[usize::from(d)])).collect())
}

/// Judges each request in turn.
pub struct Gate {
    token: Zeroizing<Vec<u8>>,
    seen: Seen,
    launched: Option<Instant>,
}

impl Gate {
    pub fn new(token: Zeroizing<Vec<u8>>) -> Self {
        Self {
            token,
            seen: Seen::default(),
            launched: None,
        }
    }

    fn knows(&self, token: &str) -> bool {
        let expected = hex(&self.token);
        self.token.len() == TOKEN_BYTES && bool::from(token.as_bytes().ct_eq(expected.as_bytes()))
    }

    /// The answer, and a fixed line for the log.
    pub fn handle(
        &mut self,
        bytes: &[u8],
        now: Instant,
        app: &dyn AppControl,
    ) -> (Answer, &'static str) {
        let parsed = (bytes.len() <= LARGEST)
            .then(|| serde_json::from_slice::<Request>(bytes).ok())
            .flatten();
        let Some(request) = parsed else {
            return (
                answer(Status::Failed, "refused"),
                "a malformed request was refused",
            );
        };
        // Nothing else about the request is looked at first.
        if !self.knows(&request.token) {
            return (
                answer(Status::Failed, "refused"),
                "an unknown token was refused",
            );
        }
        if !usable_id(&request.command_id) {
            return (
                answer(Status::Failed, "refused"),
                "a bad command id was refused",
            );
        }
        if !self.seen.first_time(&request.command_id) {
            return (
                answer(Status::Ignored, "already done"),
                "a repeated command was ignored",
            );
        }
        let (result, done) = match request.action {
            Action::Status => (
                app.running()
                    .map(|on| if on { "app running" } else { "app not running" }),
                "status was asked",
            ),
            Action::StartApp => {
                if self
                    .launched
                    .is_some_and(|at| now.duration_since(at) < COOLDOWN)
                {
                    let wait = answer(Status::Ignored, "started a moment ago");
                    return (wait, "a start was ignored during the cooldown");
                }
                self.launched = Some(now);
                let started = match app.running() {
                    Ok(true) => Ok("already running"),
                    Ok(false) => app.start().map(|()| "started"),
                    Err(why) => Err(why),
                };
                (started, "a start was asked")
            }
            Action::StopApp => (app.stop().map(|()| "asked to close"), "a stop was asked"),
        };
        match result {
            Ok(detail) => (answer(Status::Ok, detail), done),
            Err(why) => (answer(Status::Failed, why), "a command failed"),
        }
    }
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
