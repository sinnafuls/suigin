//! The window frame, drawn by the app instead of Windows.
//!
//! The window has no native decorations. A subclass of its window procedure
//! tells Windows which part of the client area is the title bar, the resize
//! border and the maximise button, so that dragging, double-click, edge
//! resizing and the Windows 11 snap layouts behave as they do natively.
#![allow(unsafe_code)]

use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_APPS, VK_LWIN,
    VK_RWIN,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetClientRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
    HTLEFT, HTMAXBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, PostMessageW,
    SC_MAXIMIZE, SC_RESTORE, SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW, WM_KEYDOWN,
    WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
    WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_SYSCHAR, WM_SYSCOMMAND,
};

/// Whether a Windows key is held. egui does not report it.
pub(crate) fn windows_key_down() -> bool {
    [VK_LWIN, VK_RWIN].into_iter().any(|key| {
        // SAFETY: GetKeyState reads this thread's key table and takes no
        // pointers.
        let state = unsafe { GetKeyState(i32::from(key)) };
        state < 0
    })
}

/// False when the user turned Windows animations off.
pub(crate) fn animations_enabled() -> bool {
    let mut on: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer, which
    // is a live i32 for the whole call.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            std::ptr::from_mut(&mut on).cast(),
            0,
        )
    };
    ok == 0 || on != 0
}

/// Where things are, in physical pixels of the client area.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Regions {
    /// Height of the title bar. Zero disables dragging.
    pub title: f32,
    /// Parts of the title bar that are controls.
    pub controls: Vec<egui::Rect>,
    pub maximise: Option<egui::Rect>,
    /// Width of the resize border.
    pub border: f32,
}

#[derive(Default)]
struct State {
    regions: Regions,
    over_maximise: bool,
    menu_key: bool,
}

struct Shared {
    state: Mutex<State>,
    ctx: egui::Context,
}

impl Shared {
    /// The lock is never held across a call into Windows, which may send the
    /// window another message before returning.
    fn with<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        change(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn hover_maximise(&self, over: bool) {
        if self.with(|s| std::mem::replace(&mut s.over_maximise, over)) != over {
            self.ctx.request_repaint();
        }
    }
}

const SUBCLASS: usize = 0x5355_4947;

/// The app's end of the window procedure.
pub(crate) struct Frame(Arc<Shared>);

impl Frame {
    /// Hooks the window. Must be called on the thread that owns it.
    pub fn install(window: &impl HasWindowHandle, ctx: &egui::Context) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = handle.hwnd.get() as HWND;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            ctx: ctx.clone(),
        });
        let data = Arc::into_raw(Arc::clone(&shared));
        // SAFETY: `hwnd` is the live window eframe just created, on this
        // thread. `data` stays valid until `procedure` reclaims it when the
        // window is destroyed.
        let ok = unsafe { SetWindowSubclass(hwnd, Some(procedure), SUBCLASS, data as usize) };
        if ok == 0 {
            // SAFETY: the subclass was not installed, so nothing else will
            // reclaim the reference made by `into_raw` above.
            drop(unsafe { Arc::from_raw(data) });
            return None;
        }
        Some(Self(shared))
    }

    pub fn set_regions(&self, regions: Regions) {
        self.0.with(|s| s.regions = regions);
    }

    /// The pointer is over the maximise button, which egui cannot see.
    pub fn over_maximise(&self) -> bool {
        self.0.with(|s| s.over_maximise)
    }

    /// The keyboard's menu key was pressed since the last call.
    pub fn take_menu_key(&self) -> bool {
        self.0.with(|s| std::mem::take(&mut s.menu_key))
    }
}

/// Which part of the frame is at `at`.
fn hit(regions: &Regions, at: egui::Pos2, size: egui::Vec2, maximised: bool) -> u32 {
    if !maximised {
        let border = regions.border;
        let (left, right) = (at.x < border, at.x >= size.x - border);
        let (top, bottom) = (at.y < border, at.y >= size.y - border);
        let code = match (left, right, top, bottom) {
            (true, _, true, _) => Some(HTTOPLEFT),
            (_, true, true, _) => Some(HTTOPRIGHT),
            (true, _, _, true) => Some(HTBOTTOMLEFT),
            (_, true, _, true) => Some(HTBOTTOMRIGHT),
            (true, ..) => Some(HTLEFT),
            (_, true, ..) => Some(HTRIGHT),
            (_, _, true, _) => Some(HTTOP),
            (.., true) => Some(HTBOTTOM),
            _ => None,
        };
        if let Some(code) = code {
            return code;
        }
    }
    if regions.maximise.is_some_and(|r| r.contains(at)) {
        HTMAXBUTTON
    } else if at.y < regions.title && !regions.controls.iter().any(|r| r.contains(at)) {
        HTCAPTION
    } else {
        HTCLIENT
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` is the pointer `install` made with `Arc::into_raw`; the
    // reference is released only below, at WM_NCDESTROY, after which Windows
    // no longer calls this procedure.
    let shared = unsafe { &*(data as *const Shared) };
    let on_maximise = wparam == HTMAXBUTTON as usize;
    match message {
        WM_NCHITTEST => {
            // Screen coordinates, signed: monitors left of the first one are
            // negative.
            let mut point = POINT {
                x: i32::from(lparam as u16 as i16),
                y: i32::from((lparam >> 16) as u16 as i16),
            };
            let mut client = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: `hwnd` is the window being asked, and both pointers are
            // live locals.
            let (ok, maximised) = unsafe {
                let ok =
                    ScreenToClient(hwnd, &mut point) != 0 && GetClientRect(hwnd, &mut client) != 0;
                (ok, IsZoomed(hwnd) != 0)
            };
            if ok {
                let at = egui::pos2(point.x as f32, point.y as f32);
                let size = egui::vec2(client.right as f32, client.bottom as f32);
                if at.x >= 0.0 && at.y >= 0.0 && at.x < size.x && at.y < size.y {
                    let code = shared.with(|s| hit(&s.regions, at, size, maximised));
                    return code as LRESULT;
                }
            }
        }
        WM_NCMOUSEMOVE => {
            shared.hover_maximise(on_maximise);
            if on_maximise {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `track` is a fully initialised local of the stated
                // size.
                unsafe { TrackMouseEvent(&mut track) };
            }
        }
        WM_NCMOUSELEAVE | WM_MOUSEMOVE => shared.hover_maximise(false),
        // The default would draw the classic button over ours.
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if on_maximise => return 0,
        WM_NCLBUTTONUP if on_maximise => {
            // SAFETY: plain calls on the window being handled; the message
            // carries no pointers.
            unsafe {
                let command = if IsZoomed(hwnd) != 0 {
                    SC_RESTORE
                } else {
                    SC_MAXIMIZE
                };
                PostMessageW(hwnd, WM_SYSCOMMAND, command as usize, 0);
            }
            return 0;
        }
        WM_KEYDOWN if wparam == usize::from(VK_APPS) => {
            shared.with(|s| s.menu_key = true);
            shared.ctx.request_repaint();
        }
        // Alt+Space opens the system menu; winit would swallow it.
        WM_SYSCHAR if wparam == usize::from(b' ') => {
            // SAFETY: passes the message to the default procedure unchanged.
            return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        }
        WM_NCDESTROY => {
            // SAFETY: removes this very subclass, then releases the reference
            // `install` handed to it. `shared` is not used afterwards.
            unsafe {
                RemoveWindowSubclass(hwnd, Some(procedure), id);
                drop(Arc::from_raw(data as *const Shared));
            }
        }
        _ => {}
    }
    // SAFETY: passes the message on unchanged.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    #[test]
    fn hit_testing_tells_the_parts_apart() {
        let regions = Regions {
            title: 40.0,
            controls: vec![Rect::from_min_size(pos2(500.0, 6.0), vec2(100.0, 28.0))],
            maximise: Some(Rect::from_min_size(pos2(720.0, 0.0), vec2(40.0, 40.0))),
            border: 6.0,
        };
        let size = vec2(800.0, 600.0);
        let at = |x, y, maximised| hit(&regions, pos2(x, y), size, maximised);
        assert_eq!(at(300.0, 20.0, false), HTCAPTION);
        assert_eq!(at(550.0, 20.0, false), HTCLIENT);
        assert_eq!(at(740.0, 20.0, false), HTMAXBUTTON);
        assert_eq!(at(300.0, 41.0, false), HTCLIENT);
        assert_eq!(at(2.0, 300.0, false), HTLEFT);
        assert_eq!(at(798.0, 598.0, false), HTBOTTOMRIGHT);
        assert_eq!(at(300.0, 2.0, false), HTTOP);
        // A maximised window cannot be resized.
        assert_eq!(at(300.0, 2.0, true), HTCAPTION);
    }
}
