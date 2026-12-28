//! [`MemoryScanner`] for Roblox clients on this PC. It reads; it never writes,
//! injects, suspends, closes handles or changes protections.
//!
//! One scan of one process takes at most [`MOST_BYTES`] and [`MOST_TIME`], at
//! most [`MOST_PER_REGION`] of any one region, in reads of at most [`CHUNK`].
//! The next goes on where it stopped.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ram_core::error::WatchError;
use ram_core::instance::ProcessKey;
use ram_core::memory::{BANNED_TEXT, CHALLENGE_TEXT, Marker, MemoryScanner, ScanResult};
use zeroize::Zeroizing;

use crate::win::memory::RemoteMemory;

/// Read by one scan of one process.
pub const MOST_BYTES: u64 = 64 << 20;
/// Spent on one scan of one process.
pub const MOST_TIME: Duration = Duration::from_secs(2);
/// Read of one region by one scan; the rest of a larger one is passed over.
// shortcut: a message deep in a region over 8 MiB is missed; upgrade when a
// live test finds one there.
pub const MOST_PER_REGION: u64 = 8 << 20;
/// One read, and so the most held in memory at once.
const CHUNK: usize = 1 << 20;
/// Regions looked at by one scan, so that a shattered address space ends too.
const MOST_REGIONS: u32 = 100_000;

pub(crate) struct Region {
    pub base: u64,
    pub size: u64,
    /// Committed, and readable without tripping a guard page.
    pub readable: bool,
}

/// Another process's address space.
pub(crate) trait Memory {
    /// The region holding `at`. `None` past the last one.
    fn region(&self, at: u64) -> Option<Region>;
    /// Fills the start of `into` and returns how much. Zero when it cannot.
    fn read(&self, at: u64, into: &mut [u8]) -> usize;
}

struct Needles {
    all: Vec<(Marker, Vec<u8>)>,
    first: [bool; 256],
    longest: usize,
}

impl Needles {
    fn new(messages: &[String]) -> Self {
        let fixed = [
            (Marker::Banned, BANNED_TEXT),
            (Marker::Challenge, CHALLENGE_TEXT),
        ];
        let custom = messages.iter().map(|m| (Marker::Custom, m.as_str()));
        let mut all = Vec::new();
        for (marker, text) in fixed.into_iter().chain(custom) {
            if !text.is_empty() {
                all.push((marker, text.as_bytes().to_vec()));
                all.push((
                    marker,
                    text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
                ));
            }
        }
        let mut first = [false; 256];
        for (_, needle) in &all {
            first[usize::from(needle[0])] = true;
        }
        let longest = all.iter().map(|(_, n)| n.len()).max().unwrap_or(1);
        Self {
            all,
            first,
            longest,
        }
    }

    /// Keeps in `best` the marker of highest precedence seen.
    fn find(&self, bytes: &[u8], best: &mut Option<Marker>) {
        for (at, _) in bytes
            .iter()
            .enumerate()
            .filter(|(_, b)| self.first[usize::from(**b)])
        {
            for (marker, needle) in &self.all {
                if bytes[at..].starts_with(needle)
                    && best.is_none_or(|had| rank(*marker) < rank(had))
                {
                    *best = Some(*marker);
                }
            }
        }
    }
}

fn rank(marker: Marker) -> u8 {
    match marker {
        Marker::Banned => 0,
        Marker::Challenge => 1,
        Marker::Custom => 2,
    }
}

/// Reads on from `from`. `done` turns true when the time is up or the scan is
/// no longer wanted.
fn walk(
    memory: &impl Memory,
    messages: &[String],
    from: u64,
    most: u64,
    done: impl Fn() -> bool,
) -> ScanResult {
    let needles = Needles::new(messages);
    let keep = needles.longest - 1;
    // Wiped when dropped: a client's memory holds its cookie.
    let mut buffer = Zeroizing::new(vec![0; keep + CHUNK]);
    // Bytes at the start of `buffer` that end just before `at`.
    let mut carried = 0;
    let (mut at, mut read, mut found) = (from, 0_u64, None);
    let mut regions = 0;
    // Where the region being read began, for this scan.
    let mut entered = None;
    let next = loop {
        // Where the next scan starts, so that a message cut in two here is
        // read whole then.
        let resume = at - carried as u64;
        if done() || read >= most || regions >= MOST_REGIONS {
            break resume;
        }
        regions += 1;
        let Some(region) = memory.region(at) else {
            break 0;
        };
        let Some(end) = region.base.checked_add(region.size).filter(|end| *end > at) else {
            break 0;
        };
        if !region.readable {
            (at, carried, entered) = (end, 0, None);
            continue;
        }
        let (start, last) = *entered.get_or_insert((at, end));
        // Another region than the one being counted.
        let taken = if last == end {
            at - start
        } else {
            entered = Some((at, end));
            0
        };
        if taken >= MOST_PER_REGION {
            (at, carried, entered) = (end, 0, None);
            continue;
        }
        let left = (end - at)
            .min(MOST_PER_REGION - taken)
            .min(most - read)
            .min(CHUNK as u64) as usize;
        let got = memory
            .read(at, &mut buffer[carried..carried + left])
            .min(left);
        read += left as u64;
        if got == 0 {
            (at, carried) = (at + left as u64, 0);
            continue;
        }
        let filled = carried + got;
        needles.find(&buffer[..filled], &mut found);
        if found == Some(Marker::Banned) {
            break 0;
        }
        at += got as u64;
        carried = filled.min(keep);
        buffer.copy_within(filled - carried..filled, 0);
    };
    // Whatever was found, the next look starts over.
    let next = if found.is_some() { 0 } else { next };
    ScanResult { found, next }
}

/// Reads the memory of clients. Blocks, so call it from a blocking task.
#[derive(Default)]
pub struct WindowsMemoryScanner;

impl MemoryScanner for WindowsMemoryScanner {
    fn scan(
        &self,
        process: ProcessKey,
        messages: &[String],
        from: u64,
        wanted: &AtomicBool,
    ) -> Result<ScanResult, WatchError> {
        let memory = RemoteMemory::open(process)?;
        let started = Instant::now();
        let done = || !wanted.load(Ordering::SeqCst) || started.elapsed() >= MOST_TIME;
        Ok(walk(&memory, messages, from, MOST_BYTES, done))
    }
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;
