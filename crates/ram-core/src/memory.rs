//! What is looked for in a client's memory. The reading is behind
//! [`MemoryScanner`]; nothing is ever written.

use std::sync::atomic::AtomicBool;

use serde::Serialize;

use crate::error::WatchError;
use crate::instance::ProcessKey;

pub const CHALLENGE_TEXT: &str = "Challenge is required to authorize the request";
pub const BANNED_TEXT: &str = "have been permanently banned";

/// The user's own messages: how many, and how long each may be.
pub const MAX_MESSAGES: usize = 10;
pub const MIN_MESSAGE_CHARS: usize = 8;
pub const MAX_MESSAGE_CHARS: usize = 200;

/// What was found, in order of precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Marker {
    Banned,
    Challenge,
    /// One of the user's own messages.
    Custom,
}

/// The lines of the user's list that are looked for.
pub fn usable_messages<S: AsRef<str>>(lines: &[S]) -> Vec<String> {
    let lines = lines.iter().map(|line| line.as_ref().trim());
    lines
        .filter(|line| (MIN_MESSAGE_CHARS..=MAX_MESSAGE_CHARS).contains(&line.chars().count()))
        .take(MAX_MESSAGES)
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanResult {
    pub found: Option<Marker>,
    /// Where the next scan of this process goes on. Zero starts over.
    pub next: u64,
}

pub trait MemoryScanner: Send + Sync {
    /// Reads part of the memory of `process`, from the address `from`, within
    /// fixed limits of bytes and time. Stops early when `wanted` turns false.
    /// An error means nothing is known: never that nothing was there.
    fn scan(
        &self,
        process: ProcessKey,
        messages: &[String],
        from: u64,
        wanted: &AtomicBool,
    ) -> Result<ScanResult, WatchError>;
}
