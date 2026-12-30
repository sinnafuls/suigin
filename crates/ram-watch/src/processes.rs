//! [`ProcessControl`] for Roblox clients on this PC.
//!
//! **Tray detection.** `is_tray` is true when the command line, read with
//! `NtQueryInformationProcess(ProcessCommandLineInformation)` under limited
//! query rights, has the argument `--launch-to-tray`. No process memory is read for it.
//! Should Windows refuse that query, a client without a window counts as tray,
//! so that doubt leads to leaving it alone.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use ram_core::error::WatchError;
use ram_core::instance::{ProcessKey, ProcessPriority, WindowRect};
use ram_core::privacy::RobloxOpen;
use ram_core::traits::{ProcessControl, ProcessSample};

use crate::win::{self, Access, Process, Window};

const CLIENT: &str = "RobloxPlayerBeta.exe";
/// May use the same local files as the client.
const STUDIO: &str = "RobloxStudioBeta.exe";
const TRAY_FLAG: &str = "--launch-to-tray";
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_POLL: Duration = Duration::from_millis(50);

/// Running Roblox clients. `close` blocks while it waits for the client, so
/// call it from a blocking task.
pub struct WindowsProcesses {
    image: String,
    /// Another program that counts as Roblox being open.
    also_open: Option<&'static str>,
    close_timeout: Duration,
    /// When each client was last sampled, and its CPU time then.
    samples: Mutex<HashMap<ProcessKey, (Instant, u64)>>,
}

impl Default for WindowsProcesses {
    fn default() -> Self {
        Self::new()
    }
}

/// CPU time used between two samples as a percentage of all processors.
fn cpu_percent(used_100ns: u64, elapsed: Duration, processors: u32) -> f32 {
    let available = elapsed.as_secs_f64() * 1e7 * f64::from(processors);
    if available <= 0.0 {
        return 0.0;
    }
    (used_100ns as f64 / available * 100.0).clamp(0.0, 100.0) as f32
}

pub(crate) fn watch_error(error: io::Error) -> WatchError {
    match error.raw_os_error() {
        Some(5) => WatchError::AccessDenied,
        // OpenProcess answers "invalid parameter" for a PID nobody has.
        Some(87) => WatchError::Gone,
        Some(1400) => WatchError::NoWindow,
        _ => WatchError::Os(error),
    }
}

/// Opens the process only if it is still the one `key` names.
pub(crate) fn open(key: ProcessKey, access: Access) -> Result<Process, WatchError> {
    let process = Process::open(key.pid, access).map_err(watch_error)?;
    if process.times().map_err(watch_error)?.created != key.started || !process.is_running() {
        return Err(WatchError::Gone);
    }
    Ok(process)
}

fn is_tray(process: &Process, has_window: bool) -> bool {
    process.has_argument(TRAY_FLAG).unwrap_or(!has_window)
}

/// The largest qualifying window of each process.
fn main_windows() -> Result<HashMap<u32, Window>, WatchError> {
    let mut largest: HashMap<u32, (u64, Window)> = HashMap::new();
    for found in win::windows().map_err(watch_error)? {
        let best = largest
            .entry(found.pid)
            .or_insert((found.area, found.window));
        if found.area > best.0 {
            *best = (found.area, found.window);
        }
    }
    Ok(largest.into_iter().map(|(pid, (_, w))| (pid, w)).collect())
}

/// The main window of the process `key` names.
pub(crate) fn main_window(key: ProcessKey) -> Result<Window, WatchError> {
    let window = main_windows()?.remove(&key.pid);
    // Checked after the search: a process alive now owned that PID throughout.
    open(key, Access::Query)?;
    window.ok_or(WatchError::NoWindow)
}

/// Whether this process is Roblox's idle one. Any doubt says no: the idle one
/// can take over a launch, and then has a window.
fn surely_tray(process: &Process, has_window: bool) -> bool {
    !has_window && process.has_argument(TRAY_FLAG).unwrap_or(false)
}

fn has_exited(key: ProcessKey) -> Result<bool, WatchError> {
    match open(key, Access::Query) {
        Ok(_) => Ok(false),
        Err(WatchError::Gone) => Ok(true),
        Err(error) => Err(error),
    }
}

impl WindowsProcesses {
    pub fn new() -> Self {
        Self {
            also_open: Some(STUDIO),
            ..Self::with_image(CLIENT, CLOSE_TIMEOUT)
        }
    }

    pub(crate) fn with_image(image: &str, close_timeout: Duration) -> Self {
        Self {
            image: image.to_owned(),
            also_open: None,
            close_timeout,
            samples: Mutex::default(),
        }
    }

    /// The tray processes, or `None` when anything else of Roblox runs.
    fn only_tray(&self) -> Result<Option<Vec<ProcessKey>>, WatchError> {
        let mut tray = Vec::new();
        let windows = main_windows()?;
        for (pid, name) in win::processes().map_err(watch_error)? {
            if self.also_open.is_some_and(|o| name.eq_ignore_ascii_case(o)) {
                return Ok(None);
            }
            if !name.eq_ignore_ascii_case(&self.image) {
                continue;
            }
            let process = match Process::open(pid, Access::Query).map_err(watch_error) {
                Ok(process) => process,
                Err(WatchError::Gone) => continue,
                Err(_) => return Ok(None),
            };
            if !process.is_running() {
                continue;
            }
            match process.times() {
                Ok(times) if surely_tray(&process, windows.contains_key(&pid)) => {
                    tray.push(ProcessKey {
                        pid,
                        started: times.created,
                    })
                }
                _ => return Ok(None),
            }
        }
        Ok(Some(tray))
    }
}

impl ProcessControl for WindowsProcesses {
    fn list(&self) -> Result<Vec<ProcessSample>, WatchError> {
        let windows = main_windows()?;
        let processors = win::processor_count();
        let mut previous = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        let mut current = HashMap::new();
        let mut found = Vec::new();
        for (pid, name) in win::processes().map_err(watch_error)? {
            if !name.eq_ignore_ascii_case(&self.image) {
                continue;
            }
            // An elevated or exiting process cannot be identified: leave it.
            let Ok(process) = Process::open(pid, Access::Query) else {
                continue;
            };
            // The PID may have been reused since the snapshot.
            let same_image = process
                .image_name()
                .is_ok_and(|name| name.eq_ignore_ascii_case(&self.image));
            let (true, true, Ok(times), Ok(memory_bytes)) = (
                same_image,
                process.is_running(),
                process.times(),
                process.working_set(),
            ) else {
                continue;
            };
            let key = ProcessKey {
                pid,
                started: times.created,
            };
            let now = Instant::now();
            let percent = previous.get(&key).map_or(0.0, |&(at, cpu)| {
                cpu_percent(times.cpu.saturating_sub(cpu), now - at, processors)
            });
            current.insert(key, (now, times.cpu));
            let window = windows.get(&pid);
            found.push(ProcessSample {
                key,
                memory_bytes,
                cpu_percent: percent,
                window_title: window.map(|w| w.title()),
                is_tray: is_tray(&process, window.is_some()),
                responding: window.map(|w| !w.is_hung()),
            });
        }
        *previous = current;
        Ok(found)
    }

    fn roblox_open(&self) -> Result<RobloxOpen, WatchError> {
        Ok(match self.only_tray()? {
            None => RobloxOpen::Client,
            Some(tray) if tray.is_empty() => RobloxOpen::Nothing,
            Some(_) => RobloxOpen::Tray,
        })
    }

    fn close_tray(&self) -> Result<(), WatchError> {
        for key in self.only_tray()?.unwrap_or_default() {
            let ended =
                open(key, Access::Terminate).and_then(|p| p.terminate().map_err(watch_error));
            if let Err(error) = ended
                && !has_exited(key).unwrap_or(false)
            {
                return Err(error);
            }
            let deadline = Instant::now() + self.close_timeout;
            while !has_exited(key)? && Instant::now() < deadline {
                thread::sleep(CLOSE_POLL);
            }
        }
        Ok(())
    }

    fn close(&self, key: ProcessKey) -> Result<(), WatchError> {
        let window = match main_window(key) {
            Ok(window) => Some(window),
            Err(WatchError::NoWindow) => None,
            Err(error) => return Err(error),
        };
        if is_tray(&open(key, Access::Query)?, window.is_some()) {
            return Err(WatchError::Os(io::Error::other(
                "Roblox's tray process is left running",
            )));
        }
        if let Some(window) = window
            && window.ask_to_close().is_ok()
        {
            let deadline = Instant::now() + self.close_timeout;
            while Instant::now() < deadline {
                if has_exited(key)? {
                    return Ok(());
                }
                thread::sleep(CLOSE_POLL);
            }
        }
        let ended = open(key, Access::Terminate).and_then(|p| p.terminate().map_err(watch_error));
        match ended {
            // It may have exited on its own in the meantime.
            Err(error) if !has_exited(key).unwrap_or(false) => Err(error),
            _ => Ok(()),
        }
    }

    /// Ends the process at once, without asking its window. The tray process
    /// is still left alone.
    fn kill(&self, key: ProcessKey) -> Result<(), WatchError> {
        let windowed = match main_window(key) {
            Ok(_) => true,
            Err(WatchError::NoWindow) => false,
            Err(error) => return Err(error),
        };
        if is_tray(&open(key, Access::Query)?, windowed) {
            return Err(WatchError::Os(io::Error::other(
                "Roblox's tray process is left running",
            )));
        }
        let ended = open(key, Access::Terminate).and_then(|p| p.terminate().map_err(watch_error));
        match ended {
            // It may have exited on its own in the meantime.
            Err(error) if !has_exited(key).unwrap_or(false) => Err(error),
            _ => Ok(()),
        }
    }

    fn suspend(&self, key: ProcessKey) -> Result<(), WatchError> {
        open(key, Access::SuspendResume)?
            .suspend()
            .map_err(watch_error)
    }

    fn resume(&self, key: ProcessKey) -> Result<(), WatchError> {
        open(key, Access::SuspendResume)?
            .resume()
            .map_err(watch_error)
    }

    fn runs(&self, program: &Path) -> Result<bool, WatchError> {
        // Both spellings are resolved, so that a short or relative one matches.
        let Ok(wanted) = std::fs::canonicalize(program) else {
            return Ok(false);
        };
        let Some(name) = wanted.file_name().and_then(|n| n.to_str()) else {
            return Ok(false);
        };
        let processes = win::processes().map_err(watch_error)?;
        let named = processes
            .iter()
            .filter(|(_, other)| other.eq_ignore_ascii_case(name));
        Ok(named.into_iter().any(|&(pid, _)| {
            let path = Process::open(pid, Access::Query).and_then(|p| p.image_path());
            let path = path.and_then(std::fs::canonicalize);
            path.is_ok_and(|path| {
                path.to_string_lossy().to_lowercase() == wanted.to_string_lossy().to_lowercase()
            })
        }))
    }

    fn start(&self, program: &Path) -> Result<(), WatchError> {
        let mut command = std::process::Command::new(program);
        if let Some(folder) = program.parent() {
            command.current_dir(folder);
        }
        // The handle is dropped: the program is never waited for or closed.
        command.spawn().map(drop).map_err(WatchError::Os)
    }

    fn set_priority(&self, key: ProcessKey, priority: ProcessPriority) -> Result<(), WatchError> {
        open(key, Access::SetInformation)?
            .set_priority(priority)
            .map_err(watch_error)
    }

    fn window_rect(&self, key: ProcessKey) -> Result<WindowRect, WatchError> {
        main_window(key)?.rect().map_err(watch_error)
    }

    fn move_window(&self, key: ProcessKey, rect: WindowRect) -> Result<(), WatchError> {
        main_window(key)?.move_to(rect).map_err(watch_error)
    }

    fn focus(&self, key: ProcessKey) -> Result<(), WatchError> {
        if main_window(key)?.focus() {
            Ok(())
        } else {
            Err(WatchError::Os(io::Error::other(
                "Windows did not let the window come to the front",
            )))
        }
    }

    fn minimise(&self, key: ProcessKey) -> Result<(), WatchError> {
        main_window(key)?.minimise();
        Ok(())
    }

    fn monitors(&self) -> Result<Vec<WindowRect>, WatchError> {
        win::monitors().map_err(watch_error)
    }

    fn memory_load(&self) -> Result<u8, WatchError> {
        win::memory_load().map_err(watch_error)
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command};

    use super::*;

    /// Keeps a console window from being counted as the stub's own.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// A copy of the stub under a name of its own, so a test only ever sees
    /// and touches processes it started.
    struct Stub {
        children: Vec<Child>,
        exe: PathBuf,
        control: WindowsProcesses,
        _folder: tempfile::TempDir,
    }

    impl Stub {
        fn new(name: &str) -> Self {
            // target/<profile>/examples/stub.exe. How deep below the profile
            // this test lies depends on Cargo's version.
            let test = std::env::current_exe().unwrap();
            let built = test
                .ancestors()
                .map(|folder| folder.join("examples").join("stub.exe"))
                .find(|stub| stub.is_file())
                .expect("build the stub example first");
            let folder = tempfile::tempdir().unwrap();
            let image = format!("rwstub-{name}-{}.exe", std::process::id());
            let exe = folder.path().join(&image);
            std::fs::copy(built, &exe).unwrap();
            Self {
                children: Vec::new(),
                exe,
                control: WindowsProcesses::with_image(&image, Duration::from_millis(600)),
                _folder: folder,
            }
        }

        fn start(&mut self, args: &[&str]) -> ProcessKey {
            let child = Command::new(&self.exe)
                .args(args)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .unwrap();
            let pid = child.id();
            self.children.push(child);
            let windowed = !args.contains(&"--no-window");
            wait_for(|| {
                let found = self.control.list().unwrap();
                found
                    .into_iter()
                    .find(|p| p.key.pid == pid && p.window_title.is_some() == windowed)
                    .map(|p| p.key)
            })
        }

        fn sample(&self, key: ProcessKey) -> ProcessSample {
            let found = self.control.list().unwrap();
            found.into_iter().find(|p| p.key == key).unwrap()
        }

        fn exit_code(&mut self) -> Option<i32> {
            let child = self.children.last_mut().unwrap();
            child.wait().unwrap().code()
        }
    }

    impl Drop for Stub {
        fn drop(&mut self) {
            for child in &mut self.children {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn wait_for<T>(mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(value) = probe() {
                return value;
            }
            assert!(Instant::now() < deadline, "timed out waiting for the stub");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn lists_priority_and_cpu() {
        let mut stub = Stub::new("list");
        let key = stub.start(&["--title", "Stub title"]);
        let sample = stub.sample(key);
        assert_eq!(sample.window_title.as_deref(), Some("Stub title"));
        assert!(sample.memory_bytes > 0);
        assert!((0.0..=100.0).contains(&sample.cpu_percent));
        assert!(!sample.is_tray);
        assert!(crate::process_started_at(key) <= time::OffsetDateTime::now_utc());
        stub.control
            .set_priority(key, ProcessPriority::BelowNormal)
            .unwrap();
        assert_eq!(stub.control.list().unwrap().len(), 1);
    }

    #[test]
    fn window_operations() {
        let mut stub = Stub::new("window");
        let key = stub.start(&[]);
        let area = stub.control.monitors().unwrap()[0];
        let target = WindowRect {
            x: area.x + 40,
            y: area.y + 50,
            width: 500,
            height: 400,
        };
        stub.control.move_window(key, target).unwrap();
        wait_for(|| (stub.control.window_rect(key).unwrap() == target).then_some(()));
        stub.control.minimise(key).unwrap();
        wait_for(|| (stub.control.window_rect(key).unwrap() != target).then_some(()));
        // Windows may refuse the foreground change to a background test.
        assert!(matches!(
            stub.control.focus(key),
            Ok(()) | Err(WatchError::Os(_))
        ));
        wait_for(|| (stub.control.window_rect(key).unwrap() == target).then_some(()));
    }

    #[test]
    fn a_suspended_client_takes_no_messages_until_it_is_resumed() {
        let mut stub = Stub::new("RamStubSuspend.exe");
        let key = stub.start(&[]);
        let window = wait_for(|| main_window(key).ok());
        let take = |title| win::tuning::set_title(window.hwnd(), title);
        take("before").unwrap();
        stub.control.suspend(key).unwrap();
        assert!(take("while frozen").is_err());
        stub.control.resume(key).unwrap();
        wait_for(|| take("after").ok());
    }

    #[test]
    fn a_program_is_found_by_its_whole_path() {
        let mut stub = Stub::new("RamStubRuns.exe");
        stub.start(&[]);
        let processes = WindowsProcesses::new();
        let own = std::env::current_exe().unwrap();
        assert!(processes.runs(&own).unwrap());
        let folder = tempfile::tempdir().unwrap();
        let same_name = folder.path().join(own.file_name().unwrap());
        std::fs::write(&same_name, b"not it").unwrap();
        assert!(!processes.runs(&same_name).unwrap());
    }

    #[test]
    fn a_window_that_takes_no_messages_is_not_responding() {
        let mut stub = Stub::new("hung");
        let key = stub.start(&["--hang"]);
        wait_for(|| (stub.sample(key).responding == Some(false)).then_some(()));
        let healthy = stub.start(&[]);
        assert_eq!(stub.sample(healthy).responding, Some(true));
        assert!(stub.control.memory_load().unwrap() <= 100);
        // Asked in vain, then ended.
        stub.control.close(key).unwrap();
        assert!(matches!(stub.control.close(key), Err(WatchError::Gone)));
    }

    #[test]
    fn wrong_creation_time_is_refused() {
        let mut stub = Stub::new("stale");
        let key = stub.start(&[]);
        let stale = ProcessKey {
            started: key.started + 1,
            ..key
        };
        let control = &stub.control;
        let rect = control.window_rect(key).unwrap();
        let results = [
            control.close(stale),
            control.set_priority(stale, ProcessPriority::Low),
            control.window_rect(stale).map(drop),
            control.move_window(stale, rect),
            control.focus(stale),
            control.minimise(stale),
        ];
        for result in results {
            assert!(matches!(result, Err(WatchError::Gone)), "{result:?}");
        }
        assert_eq!(stub.sample(key).key, key);
    }

    #[test]
    fn kill_ends_the_process_without_asking_its_window() {
        let mut stub = Stub::new("instant");
        let key = stub.start(&[]);
        stub.control.kill(key).unwrap();
        // 1 is the code `terminate` gives: the window was never asked, which
        // would have let the stub exit with 0.
        assert_eq!(stub.exit_code(), Some(1));
        assert!(matches!(stub.control.kill(key), Err(WatchError::Gone)));
    }

    #[test]
    fn kill_leaves_the_tray_process_alone() {
        let mut stub = Stub::new("tray-kill");
        let tray = stub.start(&["--no-window", "--launch-to-tray"]);
        assert!(matches!(stub.control.kill(tray), Err(WatchError::Os(_))));
        assert_eq!(stub.sample(tray).key, tray);
    }

    #[test]
    fn close_asks_the_window_first() {
        let mut stub = Stub::new("polite");
        let key = stub.start(&[]);
        stub.control.close(key).unwrap();
        // The stub exits with 0 on WM_CLOSE; 1 would mean it was terminated.
        assert_eq!(stub.exit_code(), Some(0));
        assert!(matches!(stub.control.close(key), Err(WatchError::Gone)));
    }

    #[test]
    fn close_terminates_a_client_that_stays_open() {
        let mut stub = Stub::new("stubborn");
        let key = stub.start(&["--ignore-close"]);
        stub.control.close(key).unwrap();
        assert_eq!(stub.exit_code(), Some(1));
    }

    #[test]
    fn a_client_without_a_window_is_closed_but_tray_is_not() {
        let mut stub = Stub::new("tray");
        let plain = stub.start(&["--no-window"]);
        let tray = stub.start(&["--no-window", "--launch-to-tray"]);
        // False only if the command line could be read.
        assert!(!stub.sample(plain).is_tray);
        assert!(stub.sample(tray).is_tray);
        assert!(matches!(
            stub.control.window_rect(plain),
            Err(WatchError::NoWindow)
        ));
        assert!(matches!(stub.control.close(tray), Err(WatchError::Os(_))));
        stub.control.close(plain).unwrap();
        assert_eq!(stub.sample(tray).key, tray);
    }

    #[test]
    fn cpu_is_a_share_of_the_whole_machine() {
        let second = Duration::from_secs(1);
        assert_eq!(cpu_percent(10_000_000, second, 4), 25.0);
        assert_eq!(cpu_percent(10_000_000, Duration::ZERO, 4), 0.0);
        assert_eq!(cpu_percent(u64::MAX, second, 1), 100.0);
    }

    #[test]
    fn a_tray_process_with_a_window_is_a_client() {
        let mut stub = Stub::new("tray-in-game");
        let key = stub.start(&[TRAY_FLAG]);
        wait_for(|| stub.control.window_rect(key).ok());
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Client);
        stub.control.close_tray().unwrap();
        assert_eq!(stub.control.list().unwrap().len(), 1);
    }

    #[test]
    fn the_tray_flag_inside_another_argument_is_not_the_flag() {
        let mut stub = Stub::new("tray-in-link");
        let key = stub.start(&["--no-window", "linkCode%3D--launch-to-tray%26x"]);
        assert!(!stub.sample(key).is_tray);
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Client);
    }

    #[test]
    fn another_program_of_roblox_counts_as_open() {
        let mut stub = Stub::new("studio");
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Nothing);
        // This test itself always runs.
        let own = std::env::current_exe().unwrap();
        let own = own.file_name().unwrap().to_str().unwrap().to_owned();
        stub.control.also_open = Some(own.leak());
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Client);
    }

    #[test]
    fn the_tray_process_is_ended_only_when_nothing_else_runs() {
        let mut stub = Stub::new("only-tray");
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Nothing);
        stub.start(&["--no-window", TRAY_FLAG]);
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Tray);
        // Without a window, but not surely the tray process.
        let other = stub.start(&["--no-window"]);
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Client);
        stub.control.close_tray().unwrap();
        assert_eq!(stub.control.list().unwrap().len(), 2);

        let ended = stub.children.iter_mut().find(|c| c.id() == other.pid);
        ended.unwrap().kill().unwrap();
        wait_for(|| (stub.control.roblox_open().unwrap() == RobloxOpen::Tray).then_some(()));
        stub.control.close_tray().unwrap();
        assert_eq!(stub.control.roblox_open().unwrap(), RobloxOpen::Nothing);
    }
}
