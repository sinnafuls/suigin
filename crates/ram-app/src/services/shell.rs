//! What Suigin does in Windows outside its window: the tray icon, global
//! hotkeys, notifications and opening links.
//!
//! They live on a thread of their own with a hidden window, so that none of
//! them depends on eframe's event loop, which does not pass on the messages of
//! other windows and may sleep while the main window is hidden.

use super::hotkeys::Hotkey;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tray {
    /// The raw names of the groups that can be launched.
    pub groups: Vec<String>,
    pub running: usize,
    /// Shown when the pointer rests on the icon.
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DesktopEvent {
    /// Bring the window back.
    Show,
    Exit,
    /// Picked from the menu, or its hotkey was pressed.
    Run(Action),
    /// Hotkeys Windows would not give, by what they do.
    Refused(Vec<Action>),
}

/// What a tray menu item or a global hotkey does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Launch the group of this raw name.
    Launch(String),
    CloseClient,
    Arrange,
}

pub(crate) type Listener = Box<dyn Fn(DesktopEvent) + Send>;

/// Replaced in tests. No call blocks.
pub(crate) trait Desktop: Send + Sync {
    fn listen(&self, listener: Listener);
    /// `None` removes the icon.
    fn tray(&self, tray: Option<Tray>);
    fn notify(&self, title: &str, body: &str);
    /// Replaces every hotkey registered before.
    fn hotkeys(&self, keys: Vec<(Action, Hotkey)>);
    /// Opens an `https` address in the browser.
    fn open(&self, address: &'static str);
    /// Removes the icon before the process ends. Waits for that.
    fn shutdown(&self) {}
}

pub(crate) use win::{Windows, quit_running, show_running};

mod win {
    #![allow(unsafe_code)]

    use ram_core::account::GroupKey;
    use std::cell::RefCell;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{Receiver, Sender, channel};

    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
    };
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE,
        NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONTIMEOUT, NIN_BALLOONUSERCLICK, NIN_SELECT,
        NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyMenu, DispatchMessageW, FindWindowExW, GetMessageW, GetWindowThreadProcessId,
        IDI_APPLICATION, KillTimer, LoadIconW, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
        PostMessageW, RegisterClassW, RegisterWindowMessageW, SW_SHOWNORMAL, SendMessageW,
        SetForegroundWindow, SetTimer, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
        TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_HOTKEY, WM_NULL,
        WM_TIMER, WNDCLASSW,
    };

    use super::{Action, Desktop, DesktopEvent, Listener, Tray};
    use crate::services::hotkeys::Hotkey;

    const CLASS: &str = "SuiginShell";
    const SHOW_MESSAGE: &str = "SuiginShow";
    const QUIT_MESSAGE: &str = "SuiginQuit";
    /// Commands are waiting.
    const WAKE: u32 = WM_APP;
    /// From one of the icons.
    const ICON: u32 = WM_APP + 1;
    const TRAY: u32 = 1;
    /// An icon that only lives to carry a notification while there is no tray
    /// icon.
    const PASSING: u32 = 2;
    const PASSING_TIME: u32 = 30_000;
    /// `NIN_SELECT` from the keyboard.
    const KEY_SELECT: u32 = NIN_SELECT | 1;
    const OPEN: usize = 1;
    const EXIT: usize = 2;
    const FIRST_GROUP: usize = 100;

    enum Command {
        Listen(Listener),
        Tray(Option<Tray>),
        Notify(String, String),
        Hotkeys(Vec<(Action, Hotkey)>),
        Open(&'static str),
    }

    struct State {
        commands: Receiver<Command>,
        listener: Option<Listener>,
        tray: Option<Tray>,
        /// By the number each was registered under.
        hotkeys: Vec<(Action, Hotkey)>,
        show: u32,
        quit: u32,
        taskbar: u32,
    }

    impl State {
        fn tell(&self, event: DesktopEvent) {
            if let Some(listener) = &self.listener {
                listener(event);
            }
        }
    }

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    /// Never held across a call that can send the window another message while
    /// the user waits, such as a menu.
    fn with<T>(act: impl FnOnce(&mut State) -> T) -> Option<T> {
        STATE.with(|state| state.try_borrow_mut().ok()?.as_mut().map(act))
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Fills a fixed field, cut short if needed and always ending in NUL.
    fn copy(into: &mut [u16], text: &str) {
        let room = into.len() - 1;
        let mut at = 0;
        for c in text.chars() {
            let mut units = [0; 2];
            let units = c.encode_utf16(&mut units);
            if at + units.len() > room {
                break;
            }
            into[at..at + units.len()].copy_from_slice(units);
            at += units.len();
        }
        into[at] = 0;
    }

    pub(crate) struct Windows {
        commands: Sender<Command>,
        window: isize,
    }

    impl Windows {
        /// `None` when Windows gives no window, which leaves the app without
        /// tray, hotkeys and notifications.
        pub fn start() -> Option<Self> {
            Self::start_as(CLASS)
        }

        /// Tests use a class of their own, so that the real app never finds it.
        fn start_as(class: &'static str) -> Option<Self> {
            let (commands, received) = channel();
            let (ready, window) = channel();
            std::thread::Builder::new()
                .name("shell".to_owned())
                .spawn(move || run(class, received, &ready))
                .ok()?;
            let window = window.recv().ok()?;
            Some(Self { commands, window })
        }

        fn send(&self, command: Command) {
            if self.commands.send(command).is_ok() {
                // SAFETY: posts a message without pointers. A window that is
                // gone only makes it fail.
                unsafe { PostMessageW(self.window as HWND, WAKE, 0, 0) };
            }
        }
    }

    impl Desktop for Windows {
        fn listen(&self, listener: Listener) {
            self.send(Command::Listen(listener));
        }

        fn tray(&self, tray: Option<Tray>) {
            self.send(Command::Tray(tray));
        }

        fn notify(&self, title: &str, body: &str) {
            self.send(Command::Notify(title.to_owned(), body.to_owned()));
        }

        fn hotkeys(&self, keys: Vec<(Action, Hotkey)>) {
            self.send(Command::Hotkeys(keys));
        }

        fn open(&self, address: &'static str) {
            self.send(Command::Open(address));
        }

        fn shutdown(&self) {
            if self.commands.send(Command::Tray(None)).is_ok() {
                // SAFETY: as in `send`, but returns once it was handled.
                unsafe { SendMessageW(self.window as HWND, WAKE, 0, 0) };
            }
        }
    }

    /// Asks the copy that is already running to show its window.
    pub(crate) fn show_running() -> bool {
        std::env::current_exe().is_ok_and(|exe| tell_running(CLASS, &exe, SHOW_MESSAGE))
    }

    /// Asks the copy that is already running to save and close.
    pub(crate) fn quit_running() -> bool {
        std::env::current_exe().is_ok_and(|exe| tell_running(CLASS, &exe, QUIT_MESSAGE))
    }

    /// Any program can make a window of our class, so only one whose process
    /// runs `ours` is believed, and given the foreground.
    fn tell_running(class: &str, ours: &Path, what: &str) -> bool {
        let (class, message) = (wide(class), wide(what));
        let mut window = std::ptr::null_mut();
        loop {
            // SAFETY: the class name ends in NUL; no parent and no title.
            window = unsafe {
                FindWindowExW(
                    std::ptr::null_mut(),
                    window,
                    class.as_ptr(),
                    std::ptr::null(),
                )
            };
            if window.is_null() {
                return false;
            }
            let mut process = 0;
            // SAFETY: the pointer to `process` is a live local.
            unsafe { GetWindowThreadProcessId(window, &mut process) };
            if !image(process).is_some_and(|exe| same_program(&exe, ours)) {
                continue;
            }
            // SAFETY: the messages carry no pointers.
            unsafe {
                // Without this the other copy may only flash in the taskbar.
                AllowSetForegroundWindow(process);
                return PostMessageW(window, RegisterWindowMessageW(message.as_ptr()), 0, 0) != 0;
            }
        }
    }

    /// The program a process runs, asked with limited query rights.
    fn image(process: u32) -> Option<PathBuf> {
        // SAFETY: a failed open returns null, which is checked.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
        if handle.is_null() {
            return None;
        }
        let mut path = vec![0u16; 32_768];
        let mut length = path.len() as u32;
        // SAFETY: `length` is the room in `path`; the handle is open, and closed
        // once, after its last use.
        let found = unsafe {
            let found = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length) != 0;
            CloseHandle(handle);
            found
        };
        found.then(|| OsString::from_wide(&path[..length as usize]).into())
    }

    /// The same file. An update renames the running program to `<name>.ram-old`
    /// and puts the new one in its place, so those two count as one. A copy
    /// elsewhere does not: it starts, and the account file's lock refuses it
    /// while the first one holds it.
    fn same_program(theirs: &Path, ours: &Path) -> bool {
        let plain = |path: &Path| {
            let full = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
            let text = full.to_string_lossy().to_lowercase();
            let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
            text.strip_suffix(".ram-old").unwrap_or(text).to_owned()
        };
        plain(theirs) == plain(ours)
    }

    fn run(class: &str, commands: Receiver<Command>, ready: &Sender<isize>) {
        let class = wide(class);
        let (show, taskbar) = (wide(SHOW_MESSAGE), wide("TaskbarCreated"));
        let quit = wide(QUIT_MESSAGE);
        // SAFETY: the strings end in NUL and outlive the calls; `description`
        // is fully set and names a procedure of the right shape. The window is
        // never shown.
        let window = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let mut description: WNDCLASSW = std::mem::zeroed();
            description.lpfnWndProc = Some(procedure);
            description.hInstance = instance;
            description.lpszClassName = class.as_ptr();
            RegisterClassW(&description);
            STATE.with(|state| {
                *state.borrow_mut() = Some(State {
                    commands,
                    listener: None,
                    tray: None,
                    hotkeys: Vec::new(),
                    show: RegisterWindowMessageW(show.as_ptr()),
                    quit: RegisterWindowMessageW(quit.as_ptr()),
                    taskbar: RegisterWindowMessageW(taskbar.as_ptr()),
                });
            });
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        if window.is_null() || ready.send(window as isize).is_err() {
            return;
        }
        // SAFETY: `message` is a live local that GetMessageW fills before the
        // other two read it.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn icon_data(window: HWND, id: u32) -> NOTIFYICONDATAW {
        // SAFETY: a plain C structure for which all zeroes is a valid value.
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = window;
        data.uID = id;
        data
    }

    fn notify_icon(message: u32, data: &NOTIFYICONDATAW) -> bool {
        // SAFETY: `data` is initialised and states its own size.
        unsafe { Shell_NotifyIconW(message, data) != 0 }
    }

    fn add_icon(window: HWND, id: u32) {
        let mut data = icon_data(window, id);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = ICON;
        // SAFETY: resource 1 of this program is its icon (`assets/suigin.rc`);
        // the fallback is one of Windows' own.
        data.hIcon = unsafe {
            let own = LoadIconW(
                GetModuleHandleW(std::ptr::null()),
                std::ptr::without_provenance(1),
            );
            if own.is_null() {
                LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
            } else {
                own
            }
        };
        copy(&mut data.szTip, &tooltip());
        if notify_icon(NIM_ADD, &data) {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            notify_icon(NIM_SETVERSION, &data);
        }
    }

    fn tooltip() -> String {
        let status = with(|state| state.tray.as_ref().map(|tray| tray.status.clone()));
        match status.flatten() {
            Some(status) => format!("Suigin: {status}"),
            None => "Suigin".to_owned(),
        }
    }

    fn remove_icon(window: HWND, id: u32) {
        notify_icon(NIM_DELETE, &icon_data(window, id));
    }

    /// The state is borrowed only between the calls into Windows: some of them
    /// deliver messages to this window before they return.
    fn apply(window: HWND, command: Command) {
        match command {
            Command::Listen(listener) => {
                with(|state| state.listener = Some(listener));
            }
            Command::Tray(tray) => {
                let wanted = tray.is_some();
                let had = with(|state| std::mem::replace(&mut state.tray, tray).is_some());
                match (had, wanted) {
                    (Some(false), true) => add_tray_icon(window),
                    (Some(true), false) => remove_icon(window, TRAY),
                    (Some(true), true) => {
                        let mut data = icon_data(window, TRAY);
                        data.uFlags = NIF_TIP | NIF_SHOWTIP;
                        copy(&mut data.szTip, &tooltip());
                        notify_icon(NIM_MODIFY, &data);
                    }
                    _ => {}
                }
            }
            Command::Notify(title, body) => {
                let has_tray = with(|state| state.tray.is_some()) == Some(true);
                let id = if has_tray { TRAY } else { PASSING };
                if id == PASSING {
                    add_icon(window, PASSING);
                    // SAFETY: a timer on this thread's own window.
                    unsafe { SetTimer(window, PASSING as usize, PASSING_TIME, None) };
                }
                let mut data = icon_data(window, id);
                data.uFlags = NIF_INFO;
                data.dwInfoFlags = NIIF_NONE;
                copy(&mut data.szInfoTitle, &title);
                copy(&mut data.szInfo, &body);
                notify_icon(NIM_MODIFY, &data);
            }
            Command::Hotkeys(keys) => {
                let old = with(|state| std::mem::replace(&mut state.hotkeys, keys.clone()));
                for id in 0..old.map_or(0, |old| old.len()) {
                    // SAFETY: gives back a hotkey this window registered.
                    unsafe { UnregisterHotKey(window, id as i32) };
                }
                let refused: Vec<_> = keys
                    .iter()
                    .enumerate()
                    .filter(|(id, (_, key))| {
                        let modifiers = key.modifiers | MOD_NOREPEAT;
                        // SAFETY: plain values; the window is this thread's.
                        unsafe { RegisterHotKey(window, *id as i32, modifiers, key.key) == 0 }
                    })
                    .map(|(_, (action, _))| action.clone())
                    .collect();
                if !refused.is_empty() {
                    with(|state| state.tell(DesktopEvent::Refused(refused)));
                }
            }
            Command::Open(address) => {
                if !address.starts_with("https://") {
                    return;
                }
                let (verb, address) = (wide("open"), wide(address));
                // SAFETY: both strings end in NUL; the rest may be null.
                unsafe {
                    ShellExecuteW(
                        window,
                        verb.as_ptr(),
                        address.as_ptr(),
                        std::ptr::null(),
                        std::ptr::null(),
                        SW_SHOWNORMAL,
                    )
                };
            }
        }
    }

    fn add_tray_icon(window: HWND) {
        add_icon(window, TRAY);
        // It was taken back while it was being added.
        if with(|state| state.tray.is_none()) == Some(true) {
            remove_icon(window, TRAY);
        }
    }

    /// The action of a `WM_HOTKEY`. Any program can post one, and one for an
    /// earlier registration may still be queued, so the keys must match too.
    fn pressed(hotkeys: &[(Action, Hotkey)], wparam: WPARAM, lparam: LPARAM) -> Option<Action> {
        let (action, key) = hotkeys.get(wparam)?;
        let (modifiers, code) = (lparam as u32 & 0xffff, lparam as u32 >> 16);
        (key.modifiers == modifiers && key.key == code).then(|| action.clone())
    }

    /// The tray's menu. Returns what was picked.
    fn menu(window: HWND, tray: &Tray, x: i32, y: i32) -> Option<DesktopEvent> {
        let item = |menu, flags, id: usize, text: &str| {
            // An `&` would underline the next letter.
            let text = wide(&text.replace('&', "&&"));
            // SAFETY: `menu` is live and the text ends in NUL; Windows copies it.
            unsafe { AppendMenuW(menu, flags, id, text.as_ptr()) };
        };
        // SAFETY: the menus are created, used and destroyed here; destroying
        // the outer one destroys the submenu attached to it.
        let picked = unsafe {
            let (all, groups) = (CreatePopupMenu(), CreatePopupMenu());
            item(all, MF_STRING, OPEN, "Open Suigin");
            for (at, group) in tray.groups.iter().enumerate() {
                let name = GroupKey::parse(group).name;
                item(groups, MF_STRING, FIRST_GROUP + at, &name);
            }
            let flags = if tray.groups.is_empty() {
                DestroyMenu(groups);
                MF_STRING | MF_GRAYED
            } else {
                MF_POPUP
            };
            let inner = if tray.groups.is_empty() {
                0
            } else {
                groups as usize
            };
            item(all, flags, inner, "Launch group");
            let running = match tray.running {
                1 => "1 client running".to_owned(),
                count => format!("{count} clients running"),
            };
            item(all, MF_STRING | MF_GRAYED, 0, &running);
            AppendMenuW(all, MF_SEPARATOR, 0, std::ptr::null());
            item(all, MF_STRING, EXIT, "Exit");
            // Without the foreground the menu would not close on a click away.
            SetForegroundWindow(window);
            let how = TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN;
            let picked = TrackPopupMenu(all, how, x, y, 0, window, std::ptr::null()) as usize;
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(all);
            picked
        };
        match picked {
            OPEN => Some(DesktopEvent::Show),
            EXIT => Some(DesktopEvent::Exit),
            at => {
                let group = tray.groups.get(at.checked_sub(FIRST_GROUP)?)?;
                Some(DesktopEvent::Run(Action::Launch(group.clone())))
            }
        }
    }

    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WAKE => {
                while let Some(Some(command)) = with(|state| state.commands.try_recv().ok()) {
                    apply(window, command);
                }
                return 0;
            }
            // Nobody else may destroy the window: the tray, hotkeys and the
            // check for a second copy go with it.
            WM_CLOSE => return 0,
            ICON => {
                // Version 4: the event below, the icon above, the place in
                // `wparam`.
                let (event, id) = (u32::from(lparam as u16), u32::from((lparam >> 16) as u16));
                if id == PASSING {
                    if matches!(event, NIN_BALLOONTIMEOUT | NIN_BALLOONUSERCLICK) {
                        remove_icon(window, PASSING);
                    }
                    if event == NIN_BALLOONUSERCLICK {
                        with(|state| state.tell(DesktopEvent::Show));
                    }
                } else if matches!(event, NIN_SELECT | KEY_SELECT | NIN_BALLOONUSERCLICK) {
                    with(|state| state.tell(DesktopEvent::Show));
                } else if event == WM_CONTEXTMENU
                    && let Some(Some(tray)) = with(|state| state.tray.clone())
                {
                    let x = i32::from(wparam as u16 as i16);
                    let y = i32::from((wparam >> 16) as u16 as i16);
                    if let Some(picked) = menu(window, &tray, x, y) {
                        with(|state| state.tell(picked));
                    }
                }
                return 0;
            }
            WM_HOTKEY => {
                with(|state| {
                    if let Some(action) = pressed(&state.hotkeys, wparam, lparam) {
                        state.tell(DesktopEvent::Run(action));
                    }
                });
                return 0;
            }
            WM_TIMER if wparam == PASSING as usize => {
                // SAFETY: stops the timer set for this window.
                unsafe { KillTimer(window, wparam) };
                remove_icon(window, PASSING);
                return 0;
            }
            _ => {
                let forgotten = with(|state| {
                    if message == state.show {
                        state.tell(DesktopEvent::Show);
                    }
                    if message == state.quit {
                        state.tell(DesktopEvent::Exit);
                    }
                    message == state.taskbar && state.tray.is_some()
                });
                // Explorer restarted and forgot every icon.
                if forgotten == Some(true) {
                    add_tray_icon(window);
                }
            }
        }
        // SAFETY: passes the message on unchanged.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    #[cfg(test)]
    mod tests {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;

        use super::*;

        #[test]
        fn only_a_window_of_this_program_is_believed() {
            let Some(shell) = Windows::start_as("SuiginShellOwner") else {
                unreachable!("Windows gave no window");
            };
            let ours = std::env::current_exe().unwrap();
            assert!(tell_running("SuiginShellOwner", &ours, SHOW_MESSAGE));
            // As if another program owned it.
            let other = ours.with_file_name("suigin-app.exe");
            assert!(!tell_running("SuiginShellOwner", &other, SHOW_MESSAGE));
            assert!(!tell_running("SuiginShellNobody", &ours, SHOW_MESSAGE));
            shell.shutdown();
        }

        #[test]
        fn an_updated_program_is_still_the_same_one() {
            let at = |path: &str| same_program(Path::new(path), Path::new(r"C:\Fake\Suigin.exe"));
            assert!(at(r"c:\fake\suigin.exe"));
            assert!(at(r"C:\Fake\Suigin.exe.ram-old"));
            assert!(!at(r"C:\Elsewhere\Suigin.exe"));
            assert!(!at(r"C:\Fake\Suigin2.exe"));
        }

        #[test]
        fn long_text_is_cut_and_ends_in_nul() {
            let mut field = [1u16; 6];
            copy(&mut field, "abcd\u{1f600}");
            assert_eq!(&field[..5], &[97, 98, 99, 100, 0]);
        }

        #[test]
        fn another_program_cannot_close_the_window() {
            let Some(shell) = Windows::start_as("SuiginShellTest") else {
                unreachable!("Windows gave no window");
            };
            let window = shell.window as HWND;
            // SAFETY: messages without pointers to a window of this process.
            unsafe {
                SendMessageW(window, WM_CLOSE, 0, 0);
                assert!(IsWindow(window) != 0);
            }
            // Still answering, and returns.
            shell.shutdown();
        }

        #[test]
        fn a_hotkey_message_must_name_the_registered_keys() {
            let action = Action::Launch("Farm".to_owned());
            let keys = [(
                action.clone(),
                Hotkey {
                    modifiers: 2,
                    key: 0x41,
                },
            )];
            let message = |modifiers: isize, key: isize| key << 16 | modifiers;
            assert_eq!(pressed(&keys, 0, message(2, 0x41)), Some(action));
            assert_eq!(pressed(&keys, 0, message(2, 0x42)), None);
            assert_eq!(pressed(&keys, 0, message(6, 0x41)), None);
            assert_eq!(pressed(&keys, 0, 0), None);
            assert_eq!(pressed(&keys, 1, message(2, 0x41)), None);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Mutex, PoisonError};

    use super::*;

    /// Records what the app asked for.
    #[derive(Default)]
    pub(crate) struct FakeDesktop {
        pub trays: Mutex<Vec<Option<Tray>>>,
        pub notes: Mutex<Vec<(String, String)>>,
        pub keys: Mutex<Vec<Vec<(Action, Hotkey)>>>,
        pub opened: Mutex<Vec<&'static str>>,
    }

    impl Desktop for FakeDesktop {
        fn listen(&self, _: Listener) {}

        fn tray(&self, tray: Option<Tray>) {
            self.trays
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(tray);
        }

        fn notify(&self, title: &str, body: &str) {
            self.notes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((title.to_owned(), body.to_owned()));
        }

        fn hotkeys(&self, keys: Vec<(Action, Hotkey)>) {
            self.keys
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(keys);
        }

        fn open(&self, address: &'static str) {
            self.opened
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(address);
        }
    }
}
