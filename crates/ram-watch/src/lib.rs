//! Client discovery, log parsing, windows and relaunch rules.

pub mod ages;
mod hosts;
pub mod layout;
pub mod logs;
mod memory;
mod patterns;
mod power;
mod processes;
pub mod relaunch;
pub mod rules;
mod tuning;
mod win;
pub mod workspace;

pub use hosts::WindowsHosts;
pub use memory::WindowsMemoryScanner;
pub use power::WindowsPower;
pub use processes::WindowsProcesses;
pub use tuning::WindowsTuning;

use ram_core::instance::ProcessKey;
use time::OffsetDateTime;

/// Seconds between 1601, where FILETIME starts, and 1970.
const FILETIME_UNIX_SECONDS: i64 = 11_644_473_600;

/// When the process was created, from the FILETIME in its key.
pub fn process_started_at(process: ProcessKey) -> OffsetDateTime {
    let epoch = i128::from(FILETIME_UNIX_SECONDS) * 1_000_000_000;
    let nanos = i128::from(process.started) * 100 - epoch;
    OffsetDateTime::from_unix_timestamp_nanos(nanos).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

#[cfg(test)]
mod testing {
    use ram_core::instance::ProcessKey;
    use time::OffsetDateTime;

    pub fn key(pid: u32, started: OffsetDateTime) -> ProcessKey {
        let epoch = i128::from(super::FILETIME_UNIX_SECONDS) * 1_000_000_000;
        let nanos = started.unix_timestamp_nanos() + epoch;
        ProcessKey {
            pid,
            started: u64::try_from(nanos / 100).unwrap(),
        }
    }
}
