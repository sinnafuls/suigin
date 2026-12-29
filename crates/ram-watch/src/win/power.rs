//! `SetThreadExecutionState`.

use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

use ram_core::power::Wake;

/// The request belongs to the calling thread and ends with it.
pub(crate) fn keep(wake: Wake) -> bool {
    let flags = match wake {
        Wake::Released => ES_CONTINUOUS,
        Wake::System => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
        Wake::SystemAndScreen => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
    };
    // SAFETY: takes only flags and changes the state of the calling thread.
    unsafe { SetThreadExecutionState(flags) != 0 }
}
