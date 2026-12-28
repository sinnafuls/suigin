//! The Windows calls behind [`crate::WindowsTuning`]. None touches another
//! process's memory: CPU sets need only the right to set limited information,
//! the title is a window message, and audio goes through the mixer.

use std::io;
use std::ptr::null_mut;

use ram_core::tuning::{AudioSession, Cpu};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::{Interface, PWSTR};
use windows_sys::Win32::Foundation::{FILETIME, HWND};
use windows_sys::Win32::System::SystemInformation::{
    CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
};
use windows_sys::Win32::System::Threading::{GetSystemTimes, SetProcessDefaultCpuSets};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId, IsHungAppWindow,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SetWindowLongPtrW, SetWindowPos, WM_SETTEXT,
    WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
};

use super::Process;

/// How long a window gets to take its new title.
const TITLE_TIMEOUT_MS: u32 = 200;

pub fn cpus() -> io::Result<Vec<Cpu>> {
    let mut needed = 0;
    // SAFETY: a null buffer of length 0 only asks for the size.
    unsafe { GetSystemCpuSetInformation(null_mut(), 0, &mut needed, null_mut(), 0) };
    // u64 elements align the records.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buffer` holds at least `needed` bytes.
    let ok = unsafe {
        GetSystemCpuSetInformation(
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
            null_mut(),
            0,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut found = Vec::new();
    let mut at = 0;
    while at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= needed as usize {
        // SAFETY: a whole record lies inside what Windows filled in.
        let record = unsafe {
            buffer
                .as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<SYSTEM_CPU_SET_INFORMATION>()
                .read_unaligned()
        };
        if record.Size == 0 {
            break;
        }
        at += record.Size as usize;
        if record.Type == CpuSetInformation {
            // SAFETY: the type says which member of the union was written.
            let set = unsafe { record.Anonymous.CpuSet };
            found.push(Cpu {
                id: set.Id,
                core: u32::from(set.Group) << 8 | u32::from(set.CoreIndex),
            });
        }
    }
    Ok(found)
}

/// An empty list lifts the limit. `process` needs the right to set limited
/// information.
pub fn set_cpu_sets(process: &Process, ids: &[u32]) -> io::Result<()> {
    let list = if ids.is_empty() {
        std::ptr::null()
    } else {
        ids.as_ptr()
    };
    // SAFETY: the handle is open and `list` holds `ids.len()` numbers, or is
    // null with a count of 0.
    let ok = unsafe { SetProcessDefaultCpuSets(process.raw(), list, ids.len() as u32) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// `WM_SETTEXT` with a time limit, rather than `SetWindowTextW`, which promises
/// none for a window of another process. Gives up at once on a window known to
/// be hung.
pub fn set_title(window: HWND, title: &str) -> io::Result<()> {
    let text: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut answer = 0;
    // SAFETY: `text` ends in NUL; Windows copies it into the other process for
    // this message, and only while the call lasts.
    let sent = unsafe {
        SendMessageTimeoutW(
            window,
            WM_SETTEXT,
            0,
            text.as_ptr() as isize,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            TITLE_TIMEOUT_MS,
            &mut answer,
        )
    };
    if sent == 0 {
        Err(io::Error::other("the window did not take its new title"))
    } else {
        Ok(())
    }
}

/// The style with the minimise and maximise buttons shown or taken away, or
/// `None` to leave the window alone: it is so already, or it has no title bar,
/// as in full screen.
fn restyled(style: u32, shown: bool) -> Option<u32> {
    const BUTTONS: u32 = WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
    if style & WS_CAPTION != WS_CAPTION {
        return None;
    }
    let wanted = if shown {
        style | BUTTONS
    } else {
        style & !BUTTONS
    };
    (wanted != style).then_some(wanted)
}

/// Says whether the window was changed.
pub fn set_window_buttons(window: HWND, shown: bool) -> io::Result<bool> {
    // SAFETY: both calls take any handle and keep nothing.
    if unsafe { IsHungAppWindow(window) } != 0 {
        // Changing the style waits for the window to answer.
        return Err(io::Error::other("the window does not respond"));
    }
    // SAFETY: as above; a window that is gone answers 0, which has no caption.
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32;
    let Some(style) = restyled(style, shown) else {
        return Ok(false);
    };
    // SAFETY: only the style of a window is replaced; no pointer is passed.
    if unsafe { SetWindowLongPtrW(window, GWL_STYLE, style as isize) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let redraw = SWP_FRAMECHANGED
        | SWP_NOMOVE
        | SWP_NOSIZE
        | SWP_NOZORDER
        | SWP_NOACTIVATE
        | SWP_ASYNCWINDOWPOS;
    // SAFETY: the position and size are ignored under these flags.
    if unsafe { SetWindowPos(window, null_mut(), 0, 0, 0, 0, redraw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

/// The process of the foreground window.
pub fn foreground() -> Option<u32> {
    let mut pid = 0;
    // SAFETY: neither call keeps the pointer; a null window leaves `pid` 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    (pid != 0).then_some(pid)
}

/// Idle and total processor time of the PC, in 100 ns units.
pub fn pc_times() -> io::Result<(u64, u64)> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all three outputs are live locals.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ticks =
        |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    // Kernel time includes the idle time.
    Ok((ticks(idle), ticks(kernel).saturating_add(ticks(user))))
}

/// COM on this thread for as long as it lives.
struct Com(bool);

impl Com {
    fn start() -> Self {
        // SAFETY: no reserved pointer. A thread already set up another way
        // answers with an error, and COM works on it all the same.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful call on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// The text, which COM allocated, is freed here.
fn taken(text: PWSTR) -> String {
    // SAFETY: a NUL-terminated string from COM, read and then freed once.
    unsafe {
        let copy = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        copy
    }
}

/// Calls `each` for every session on every active playback device.
fn sessions(
    mut each: impl FnMut(&IAudioSessionControl2) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    let _com = Com::start();
    // SAFETY: COM is set up, and every interface is released before `_com`.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for device in 0..devices.GetCount()? {
            let manager: IAudioSessionManager2 =
                devices.Item(device)?.Activate(CLSCTX_ALL, None)?;
            let list = manager.GetSessionEnumerator()?;
            for at in 0..list.GetCount()? {
                // One that ends meanwhile does not hide the others.
                let Ok(session) = list
                    .GetSession(at)
                    .and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                each(&session)?;
            }
        }
    }
    Ok(())
}

pub fn audio(pids: &[u32]) -> windows::core::Result<Vec<AudioSession>> {
    let mut found = Vec::new();
    sessions(|session| {
        // SAFETY: the interface is live. A session shared by several processes
        // answers with a code that is not 0, and is passed over.
        unsafe {
            let Ok(pid) = session.GetProcessId() else {
                return Ok(());
            };
            if pids.contains(&pid) {
                let volume: ISimpleAudioVolume = session.cast()?;
                found.push(AudioSession {
                    pid,
                    id: taken(session.GetSessionInstanceIdentifier()?),
                    app: taken(session.GetSessionIdentifier()?),
                    muted: volume.GetMute()?.as_bool(),
                });
            }
        }
        Ok(())
    })?;
    Ok(found)
}

/// Mutes one session. Never the device, which would silence the whole PC.
pub fn set_mute(wanted: &AudioSession, muted: bool) -> windows::core::Result<()> {
    sessions(|session| {
        // SAFETY: the interface is live; no event context is passed.
        unsafe {
            if session.GetProcessId().ok() == Some(wanted.pid)
                && taken(session.GetSessionInstanceIdentifier()?) == wanted.id
            {
                let volume: ISimpleAudioVolume = session.cast()?;
                volume.SetMute(muted, std::ptr::null())?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_buttons_of_a_titled_window_change() {
        const BOTH: u32 = WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
        const OTHER: u32 = 0x1408_0000;
        const TITLED: u32 = WS_CAPTION | OTHER;
        for (style, shown, wanted) in [
            (TITLED | BOTH, false, Some(TITLED)),
            (TITLED | WS_MINIMIZEBOX, false, Some(TITLED)),
            (TITLED, false, None),
            (TITLED, true, Some(TITLED | BOTH)),
            (TITLED | BOTH, true, None),
            // Full screen: no title bar.
            (OTHER | BOTH, false, None),
            (OTHER, true, None),
        ] {
            assert_eq!(restyled(style, shown), wanted, "{style:#x} {shown}");
        }
    }
}
