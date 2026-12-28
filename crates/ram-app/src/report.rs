//! The error report the user reads and sends by hand, and the same entries for
//! the address they may choose to have them sent to.
//!
//! It is built from what is known to be safe, not by cleaning up free text: the
//! version, the Windows build and, for each recent warning or error of Suigin's
//! own code, its time, level and place in that code. The sentence is included
//! only when it is one listed here. No other field of a log entry is ever read,
//! so nothing about an account, a server or this PC can slip in.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use time::OffsetDateTime;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

/// Entries kept in memory.
const KEPT: usize = 100;
/// The report is cut to this.
const MAX_BYTES: usize = 16 * 1024;

/// Sentences with nothing filled into them. One that is missing here only
/// leaves its place in the code in the report.
const MESSAGES: [&str; 27] = [
    "request failed",
    "an earlier update could not be tidied up",
    "internal error",
    "the app could not start",
    "the time of the update check could not be saved",
    "updates could not be set up",
    "a window was not moved into place",
    "clients could not be checked",
    "the previous client stayed open",
    "the server list could not be read",
    "a client's sound was not changed",
    "a window was not sized",
    "the CPU limit was not set",
    "the audio sessions could not be read",
    "session check failed",
    "a sign-in was not renewed",
    "renewing sign-ins stopped",
    "nowhere to relaunch to",
    "an unreadable frame-rate journal was dropped",
    "the frame-rate cap was not restored",
    "an earlier frame-rate cap was not restored",
    "the client cookie file is not held",
    "the API audit log could not be completed",
    "unblocking stopped early",
    "a local API connection was not accepted",
    "the API audit log could not be written",
    "the muted clients could not be noted",
];

static RECENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
/// Entries not yet taken for sending.
static UNSENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Keeps the warnings and errors of this run. Add it to the log.
pub struct Recent;

#[derive(Default)]
struct Safe {
    message: Option<&'static str>,
    place: Option<String>,
}

impl Visit for Safe {
    fn record_str(&mut self, field: &Field, value: &str) {
        // Where a panic happened. A path of this project is relative; one of
        // a dependency holds the Windows user name and is left out.
        if field.name() == "place" {
            self.place = value.starts_with("crates").then(|| value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let text = format!("{value:?}");
            self.message = MESSAGES.iter().find(|m| **m == text).copied();
        }
    }
}

fn entry(event: &Event<'_>) -> Option<String> {
    let meta = event.metadata();
    let ours = meta.target().starts_with("ram_") || meta.target().starts_with("suigin_");
    if !ours || *meta.level() > Level::WARN {
        return None;
    }
    let mut safe = Safe::default();
    event.record(&mut safe);
    let at = OffsetDateTime::now_utc();
    let mut line = format!(
        "{} {:02}:{:02}:{:02} {} {} line {}",
        at.date(),
        at.hour(),
        at.minute(),
        at.second(),
        meta.level(),
        meta.target(),
        meta.line().unwrap_or(0),
    );
    if let Some(message) = safe.message {
        line.push_str(": ");
        line.push_str(message);
    }
    if let Some(place) = safe.place {
        line.push_str(&format!(" (at {place})"));
    }
    Some(line)
}

impl<S: Subscriber> Layer<S> for Recent {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if let Some(line) = entry(event) {
            keep(&RECENT, line.clone());
            keep(&UNSENT, line);
        }
    }
}

/// Appends, dropping the oldest once [`KEPT`] are held.
fn keep(queue: &Mutex<VecDeque<String>>, line: String) {
    let mut queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
    if queue.len() >= KEPT {
        queue.pop_front();
    }
    queue.push_back(line);
}

/// The entries since the last call, oldest first. At most [`KEPT`].
pub(crate) fn take_unsent() -> Vec<String> {
    let mut unsent = UNSENT.lock().unwrap_or_else(PoisonError::into_inner);
    unsent.drain(..).collect()
}

/// The body of one post: the version, the Windows build and the entries.
pub(crate) fn batch(windows: &str, entries: &[String]) -> String {
    serde_json::json!({
        "app": "suigin",
        "version": env!("CARGO_PKG_VERSION"),
        "windows": windows,
        "entries": entries,
    })
    .to_string()
}

fn compose(windows: &str, newest_last: &[String]) -> String {
    let mut text = format!(
        "Suigin {}\nWindows {windows}\n\nWarnings and errors since Suigin started (UTC), \
         newest first:\n",
        env!("CARGO_PKG_VERSION"),
    );
    if newest_last.is_empty() {
        text.push_str("none\n");
    }
    for line in newest_last.iter().rev() {
        if text.len() + line.len() + 1 > MAX_BYTES {
            break;
        }
        text.push_str(line);
        text.push('\n');
    }
    text
}

pub(crate) fn text(windows: &str) -> String {
    let recent = RECENT.lock().unwrap_or_else(PoisonError::into_inner);
    let lines: Vec<String> = recent.iter().cloned().collect();
    compose(windows, &lines)
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
