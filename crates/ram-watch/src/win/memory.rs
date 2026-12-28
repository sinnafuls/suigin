//! The three calls that look into another process: open with read rights, ask
//! what is at an address, and copy from it. Nothing here writes.

use std::ffi::c_void;

use ram_core::error::WatchError;
use ram_core::instance::ProcessKey;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
    VirtualQueryEx,
};

use super::{Access, Process};
use crate::memory::{Memory, Region};

/// Whether a region of this state and protection may be read.
pub(crate) fn is_readable(state: u32, protect: u32) -> bool {
    const READABLE: u32 = PAGE_READONLY
        | PAGE_READWRITE
        | PAGE_WRITECOPY
        | PAGE_EXECUTE_READ
        | PAGE_EXECUTE_READWRITE
        | PAGE_EXECUTE_WRITECOPY;
    state == MEM_COMMIT && protect & PAGE_GUARD == 0 && protect & READABLE != 0
}

/// A client opened for reading.
pub(crate) struct RemoteMemory(Process);

impl RemoteMemory {
    /// Only when the process is still the one `key` names.
    pub fn open(key: ProcessKey) -> Result<Self, WatchError> {
        crate::processes::open(key, Access::ReadMemory).map(Self)
    }
}

impl Memory for RemoteMemory {
    fn region(&self, at: u64) -> Option<Region> {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let size = size_of::<MEMORY_BASIC_INFORMATION>();
        // SAFETY: the handle is open with query rights, `at` is only an address
        // in the other process, and `info` is a live local of `size` bytes.
        let written =
            unsafe { VirtualQueryEx(self.0.raw(), at as usize as *const c_void, &mut info, size) };
        (written != 0).then(|| Region {
            base: info.BaseAddress as usize as u64,
            size: info.RegionSize as u64,
            readable: is_readable(info.State, info.Protect),
        })
    }

    fn read(&self, at: u64, into: &mut [u8]) -> usize {
        let mut read = 0;
        // SAFETY: the handle is open with read rights, `at` is only an address
        // in the other process, `into` is writable for its whole length and
        // `read` is a valid output.
        unsafe {
            ReadProcessMemory(
                self.0.raw(),
                at as usize as *const c_void,
                into.as_mut_ptr().cast(),
                into.len(),
                &mut read,
            )
        };
        // A partial copy returns failure but says how far it got.
        read.min(into.len())
    }
}
