//! Notices a second start. The vault's own lock stays the real guard.

use super::shell::show_running;

pub use win::Instance;

/// Held while this copy of the app runs. `None` when another copy is running
/// and was asked to show its window, so this one has nothing to do.
pub fn claim() -> Option<Instance> {
    let instance = Instance::new(r"Local\SuiginApp");
    // A copy without a window yet cannot answer; then both start.
    if instance.first || !show_running() {
        Some(instance)
    } else {
        None
    }
}

mod win {
    #![allow(unsafe_code)]

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    pub struct Instance {
        handle: HANDLE,
        pub(super) first: bool,
    }

    impl Instance {
        pub(super) fn new(name: &str) -> Self {
            let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: the name ends in NUL; no security attributes are passed.
            // The error is read at once, before anything can replace it.
            let (handle, error) = unsafe {
                let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
                (handle, GetLastError())
            };
            Self {
                handle,
                first: handle.is_null() || error != ERROR_ALREADY_EXISTS,
            }
        }
    }

    impl Drop for Instance {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: the handle is owned by this value and closed once.
                unsafe { CloseHandle(self.handle) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_first_only_once_until_it_is_let_go() {
        let name = format!(r"Local\suigin-test-{}", uuid::Uuid::new_v4().simple());
        let first = Instance::new(&name);
        assert!(first.first);
        assert!(!Instance::new(&name).first);
        drop(first);
        assert!(Instance::new(&name).first);
    }
}
