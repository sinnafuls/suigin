//! Every Windows call. Processes are opened with limited query rights, plus
//! terminate or set-information for the one call that needs it. Only the
//! opt-in memory scan in [`memory`] asks to read another process's memory.
//! Nothing writes it.
#![allow(unsafe_code)]

pub(crate) mod memory;
pub(crate) mod power;
pub(crate) mod tuning;

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};

use ram_core::instance::{ProcessPriority, WindowRect};
use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
use windows_sys::Win32::Foundation::{
    FILETIME, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT, STILL_ACTIVE, UNICODE_STRING,
};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, ALL_PROCESSOR_GROUPS, BELOW_NORMAL_PRIORITY_CLASS,
    GetActiveProcessorCount, GetExitCodeProcess, GetProcessTimes, IDLE_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_LIMITED_INFORMATION,
    PROCESS_SUSPEND_RESUME, PROCESS_TERMINATE, PROCESS_VM_READ, QueryFullProcessImageNameW,
    SetPriorityClass, TerminateProcess,
};
use windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_STYLE, GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, IsZoomed,
    PostMessageW, SW_RESTORE, SW_SHOWMINNOACTIVE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER,
    SetForegroundWindow, SetWindowPos, ShowWindowAsync, WINDOWPLACEMENT, WM_CLOSE, WS_CAPTION,
};
use windows_sys::core::BOOL;
use zeroize::Zeroizing;

// Exported by ntdll on every supported Windows, but in no SDK header.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}

fn status(status: i32) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::other(format!(
            "Windows refused (status {status:#x})"
        )))
    } else {
        Ok(())
    }
}

/// `ProcessCommandLineInformation`: the kernel copies the command line out for
/// a caller holding only limited query rights (Windows 8.1 and later).
const COMMAND_LINE_CLASS: i32 = 60;
/// `MONITORINFOF_PRIMARY`.
const PRIMARY_MONITOR: u32 = 1;

fn check(ok: BOOL) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Text up to the first NUL.
fn wide_text(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

pub fn processor_count() -> u32 {
    // SAFETY: takes a constant and has no pointers.
    unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1)
}

/// Whether the drive with this letter is on another computer.
pub fn is_network_drive(letter: u8) -> bool {
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: `root` is a NUL-terminated string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

/// Percentage of physical memory in use.
pub fn memory_load() -> io::Result<u8> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a live local with its length set.
    check(unsafe { GlobalMemoryStatusEx(&mut status) })?;
    Ok(status.dwMemoryLoad.min(100) as u8)
}

/// PID and executable file name of every process.
pub fn processes() -> io::Result<Vec<(u32, String)>> {
    // SAFETY: no pointers are passed; the result is checked below.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a valid handle that nothing else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot is open and `entry` has its size set.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        found.push((entry.th32ProcessID, wide_text(&entry.szExeFile)));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Ok(found)
}

#[derive(Clone, Copy)]
pub enum Access {
    Query,
    Terminate,
    SetInformation,
    /// For CPU sets, which need no more than this.
    SetLimited,
    SuspendResume,
    /// What `VirtualQueryEx` and `ReadProcessMemory` are documented to need.
    ReadMemory,
}

/// An open process handle, closed on drop.
pub struct Process(OwnedHandle);

pub struct Times {
    pub created: u64,
    /// Kernel plus user time, in 100 ns units.
    pub cpu: u64,
}

fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

impl Process {
    pub fn open(pid: u32, access: Access) -> io::Result<Self> {
        let rights = PROCESS_QUERY_LIMITED_INFORMATION
            | match access {
                Access::Query => 0,
                Access::Terminate => PROCESS_TERMINATE,
                Access::SetInformation => PROCESS_SET_INFORMATION,
                Access::SetLimited => PROCESS_SET_LIMITED_INFORMATION,
                Access::SuspendResume => PROCESS_SUSPEND_RESUME,
                Access::ReadMemory => PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
            };
        // SAFETY: no pointers are passed; the result is checked below.
        let raw = unsafe { OpenProcess(rights, 0, pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid handle that nothing else owns.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(raw) }))
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    pub fn times(&self) -> io::Result<Times> {
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: the handle is open and all four outputs are valid.
        check(unsafe {
            GetProcessTimes(
                self.raw(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        })?;
        Ok(Times {
            created: ticks(created),
            cpu: ticks(kernel).saturating_add(ticks(user)),
        })
    }

    pub fn is_running(&self) -> bool {
        let mut code = 0;
        // SAFETY: the handle is open and `code` is a valid output.
        let ok = unsafe { GetExitCodeProcess(self.raw(), &mut code) };
        ok != 0 && code == STILL_ACTIVE as u32
    }

    /// File name of the executable.
    pub fn image_name(&self) -> io::Result<String> {
        let path = self.image_path()?;
        Ok(path.rsplit('\\').next().unwrap_or_default().to_owned())
    }

    /// Full path of the executable.
    pub fn image_path(&self) -> io::Result<String> {
        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        // SAFETY: `length` holds the capacity of `buffer`.
        check(unsafe {
            QueryFullProcessImageNameW(self.raw(), 0, buffer.as_mut_ptr(), &mut length)
        })?;
        Ok(wide_text(&buffer))
    }

    pub fn working_set(&self) -> io::Result<u64> {
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: `counters` is valid for `size` bytes.
        check(unsafe { K32GetProcessMemoryInfo(self.raw(), &mut counters, size) })?;
        Ok(counters.WorkingSetSize as u64)
    }

    /// Whether `flag` is one of the arguments, not a part of one; `None` when
    /// Windows will not say. The command line holds the login ticket, so it never leaves here.
    pub fn has_argument(&self, flag: &str) -> Option<bool> {
        // u64 elements align the UNICODE_STRING header. 64 KiB of text fits.
        // Wiped on every way out, the early returns included.
        let mut buffer = Zeroizing::new(vec![0u64; 8200]);
        let bytes = (buffer.len() * size_of::<u64>()) as u32;
        let mut written = 0;
        // SAFETY: `buffer` is valid for `bytes` bytes and `written` is valid.
        let status = unsafe {
            NtQueryInformationProcess(
                self.raw(),
                COMMAND_LINE_CLASS,
                buffer.as_mut_ptr().cast(),
                bytes,
                &mut written,
            )
        };
        if status < 0 {
            return None;
        }
        // SAFETY: on success the buffer starts with a UNICODE_STRING.
        let header = unsafe { buffer.as_ptr().cast::<UNICODE_STRING>().read() };
        let start = (header.Buffer as usize).checked_sub(buffer.as_ptr() as usize)?;
        let length = usize::from(header.Length);
        if start % 2 != 0 || start.checked_add(length)? > bytes as usize {
            return None;
        }
        // SAFETY: the range was just checked to lie inside `buffer`.
        let text = unsafe {
            std::slice::from_raw_parts(buffer.as_ptr().cast::<u16>().add(start / 2), length / 2)
        };
        let flag: Vec<u16> = flag.encode_utf16().collect();
        let ends = |c: &u16| b" \t\"".map(u16::from).contains(c);
        Some(text.split(ends).any(|argument| argument == flag))
    }

    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is open; a missing right is reported as an error.
        check(unsafe { TerminateProcess(self.raw(), 1) })
    }

    /// Stops all of the process's threads. Each call needs one [`Self::resume`].
    pub fn suspend(&self) -> io::Result<()> {
        // SAFETY: the handle is open; a missing right is reported as a status.
        status(unsafe { NtSuspendProcess(self.raw()) })
    }

    pub fn resume(&self) -> io::Result<()> {
        // SAFETY: as above.
        status(unsafe { NtResumeProcess(self.raw()) })
    }

    pub fn set_priority(&self, priority: ProcessPriority) -> io::Result<()> {
        let class = match priority {
            ProcessPriority::Low => IDLE_PRIORITY_CLASS,
            ProcessPriority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            ProcessPriority::Normal => NORMAL_PRIORITY_CLASS,
            ProcessPriority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
        };
        // SAFETY: the handle is open; a missing right is reported as an error.
        check(unsafe { SetPriorityClass(self.raw(), class) })
    }
}

/// Runs `body` with this thread per-monitor DPI aware, so that window and
/// monitor coordinates are physical pixels whatever the host process declared.
fn physical<T>(body: impl FnOnce() -> T) -> T {
    // SAFETY: sets a per-thread mode; the old value is restored below.
    let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let result = body();
    if !old.is_null() {
        // SAFETY: `old` was returned by the call above.
        unsafe { SetThreadDpiAwarenessContext(old) };
    }
    result
}

fn to_rect(rect: RECT) -> WindowRect {
    WindowRect {
        x: rect.left,
        y: rect.top,
        width: rect.right.saturating_sub(rect.left).max(0) as u32,
        height: rect.bottom.saturating_sub(rect.top).max(0) as u32,
    }
}

/// A visible, unowned, captioned top-level window.
#[derive(Clone, Copy)]
pub struct Window(usize);

pub struct FoundWindow {
    pub window: Window,
    pub pid: u32,
    /// Of the restored window, so a minimised one still ranks by its real size.
    pub area: u64,
}

unsafe extern "system" fn collect_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the vector passed by `windows`, alive for the whole
    // enumeration and not otherwise borrowed during it.
    let found = unsafe { &mut *(data as *mut Vec<FoundWindow>) };
    let mut pid = 0;
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: these only query `hwnd` and write to valid locals; a window that
    // vanished makes them return zero.
    let wanted = unsafe {
        IsWindowVisible(hwnd) != 0
            && GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && GetWindowPlacement(hwnd, &mut placement) != 0
    };
    if wanted {
        let size = to_rect(placement.rcNormalPosition);
        found.push(FoundWindow {
            window: Window(hwnd as usize),
            pid,
            area: u64::from(size.width) * u64::from(size.height),
        });
    }
    1
}

pub fn windows() -> io::Result<Vec<FoundWindow>> {
    let mut found: Vec<FoundWindow> = Vec::new();
    physical(|| {
        // SAFETY: the callback gets a pointer to `found`, used only during
        // this call.
        check(unsafe { EnumWindows(Some(collect_window), &raw mut found as LPARAM) })
    })?;
    Ok(found)
}

impl Window {
    pub(crate) fn hwnd(self) -> HWND {
        self.0 as HWND
    }

    /// Whether Windows considers the window hung: it has not taken a message
    /// for a few seconds. Sends the window nothing.
    pub fn is_hung(self) -> bool {
        // SAFETY: only queries the window; one that is gone is not hung.
        unsafe { IsHungAppWindow(self.hwnd()) != 0 }
    }

    pub fn title(self) -> String {
        let mut buffer = [0u16; 512];
        // SAFETY: the length passed is the buffer's.
        unsafe { GetWindowTextW(self.hwnd(), buffer.as_mut_ptr(), buffer.len() as i32) };
        wide_text(&buffer)
    }

    pub fn rect(self) -> io::Result<WindowRect> {
        physical(|| {
            let mut rect = RECT::default();
            // SAFETY: `rect` is a valid output.
            check(unsafe { GetWindowRect(self.hwnd(), &mut rect) })?;
            Ok(to_rect(rect))
        })
    }

    pub fn move_to(self, to: WindowRect) -> io::Result<()> {
        let width = i32::try_from(to.width).unwrap_or(i32::MAX);
        let height = i32::try_from(to.height).unwrap_or(i32::MAX);
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        physical(|| {
            // SAFETY: these take no pointers and fail on a dead window.
            if unsafe { IsIconic(self.hwnd()) != 0 || IsZoomed(self.hwnd()) != 0 } {
                // SAFETY: as above.
                unsafe { ShowWindowAsync(self.hwnd(), SW_RESTORE) };
            }
            // Twice: arriving on a monitor with another DPI, the window
            // rescales itself after the first move.
            for _ in 0..2 {
                // SAFETY: no pointers; the insert-after handle is ignored.
                check(unsafe {
                    SetWindowPos(self.hwnd(), null_mut(), to.x, to.y, width, height, flags)
                })?;
            }
            Ok(())
        })
    }

    pub fn minimise(self) {
        // SAFETY: posts a show request; no pointers.
        unsafe { ShowWindowAsync(self.hwnd(), SW_SHOWMINNOACTIVE) };
    }

    /// False when Windows refused to change the foreground window.
    pub fn focus(self) -> bool {
        // SAFETY: none of these calls takes pointers.
        unsafe {
            if IsIconic(self.hwnd()) != 0 {
                ShowWindowAsync(self.hwnd(), SW_RESTORE);
            }
            SetForegroundWindow(self.hwnd()) != 0
        }
    }

    pub fn ask_to_close(self) -> io::Result<()> {
        // SAFETY: WM_CLOSE carries no pointers.
        check(unsafe { PostMessageW(self.hwnd(), WM_CLOSE, 0, 0) })
    }
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: `data` is the vector passed by `monitors`, alive for the call.
    let found = unsafe { &mut *(data as *mut Vec<(bool, WindowRect)>) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` has its size set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
        let primary = info.dwFlags & PRIMARY_MONITOR != 0;
        found.push((primary, to_rect(info.rcWork)));
    }
    1
}

/// Work areas, primary first.
pub fn monitors() -> io::Result<Vec<WindowRect>> {
    let mut found: Vec<(bool, WindowRect)> = Vec::new();
    physical(|| {
        // SAFETY: the callback gets a pointer to `found`, used only during
        // this call.
        check(unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(collect_monitor),
                &raw mut found as LPARAM,
            )
        })
    })?;
    found.sort_by_key(|&(primary, area)| (!primary, area.x, area.y));
    Ok(found.into_iter().map(|(_, area)| area).collect())
}
