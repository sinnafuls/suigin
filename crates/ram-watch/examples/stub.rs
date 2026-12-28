//! Stands in for a Roblox client in the process tests. It opens one small
//! window, unless `--no-window`, and exits with 0 when asked to close, unless
//! `--ignore-close`. With `--hang` it never takes a message. It gives up after a minute so no test can leave it behind.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let title = args
        .iter()
        .position(|a| a == "--title")
        .and_then(|i| args.get(i + 1))
        .map_or("Stub", String::as_str);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(60));
        std::process::exit(2);
    });
    if has("--no-window") {
        loop {
            std::thread::park();
        }
    }
    win::run(title, has("--ignore-close"), has("--hang"));
}

mod win {
    #![allow(unsafe_code)]

    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, PostQuitMessage,
        RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, WM_CLOSE, WM_DESTROY, WNDCLASSW,
        WS_OVERLAPPEDWINDOW,
    };

    static IGNORE_CLOSE: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn handle(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_CLOSE && IGNORE_CLOSE.load(Ordering::Relaxed) {
            return 0;
        }
        if message == WM_DESTROY {
            // SAFETY: called on the thread that runs the message loop.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        // SAFETY: passes on the arguments Windows gave us.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn run(title: &str, ignore_close: bool, hang: bool) {
        IGNORE_CLOSE.store(ignore_close, Ordering::Relaxed);
        let class = wide("RamWatchStub");
        let title = wide(title);
        // SAFETY: the class and title strings are NUL-terminated and outlive
        // the window; `handle` has the window procedure signature.
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance = GetModuleHandleW(null());
            let definition = WNDCLASSW {
                lpfnWndProc: Some(handle),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&definition);
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                100,
                100,
                320,
                240,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            ShowWindow(window, SW_SHOWNOACTIVATE);
            if hang {
                loop {
                    std::thread::park();
                }
            }
            let mut message = MSG::default();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    }
}
