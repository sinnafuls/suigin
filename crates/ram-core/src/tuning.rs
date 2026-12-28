//! The rest of what Suigin asks Windows about clients, behind a trait so that
//! tests can fake it.

use std::collections::HashSet;

use crate::error::WatchError;
use crate::instance::ProcessKey;

/// One logical processor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cpu {
    /// The CPU set ID.
    pub id: u32,
    /// Shared by the logical processors of one core.
    pub core: u32,
}

/// An audio session in the Windows mixer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSession {
    pub pid: u32,
    /// Of this session alone.
    pub id: String,
    /// What Windows remembers volume and mute under.
    pub app: String,
    pub muted: bool,
}

/// Limits on client processes, their own audio sessions and their window
/// titles. Never the volume of the PC, and never another process's memory.
pub trait ClientTuning: Send + Sync {
    fn cpus(&self) -> Result<Vec<Cpu>, WatchError>;
    /// The processors the client should run on. An empty list lifts the limit.
    fn limit_cpus(&self, process: ProcessKey, ids: &[u32]) -> Result<(), WatchError>;
    /// The sessions of these processes.
    fn audio(&self, pids: &[u32]) -> Result<Vec<AudioSession>, WatchError>;
    fn set_mute(&self, session: &AudioSession, muted: bool) -> Result<(), WatchError>;
    /// The apps Windows may still remember as muted by us.
    fn muted_apps(&self) -> HashSet<String>;
    fn remember_muted(&self, apps: &HashSet<String>);
    /// Must return soon even when the window is hung.
    fn set_title(&self, process: ProcessKey, title: &str) -> Result<(), WatchError>;
    /// Shows or takes away the minimise and maximise buttons of the client's
    /// window. Says whether the window was changed. A window without a title
    /// bar is left as it is.
    fn window_buttons(&self, process: ProcessKey, shown: bool) -> Result<bool, WatchError>;
    /// The process that owns the foreground window.
    fn foreground(&self) -> Option<u32>;
    /// Idle and total processor time of the PC since it started.
    fn pc_times(&self) -> Result<(u64, u64), WatchError>;
}
