//! The Windows calls against stub processes. Nothing here mutes anything.

use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use ram_core::instance::ProcessKey;
use ram_core::traits::ProcessControl;

use super::*;
use crate::WindowsProcesses;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct Stub {
    child: Child,
    control: WindowsProcesses,
    key: ProcessKey,
    _folder: tempfile::TempDir,
}

impl Stub {
    fn start(name: &str, args: &[&str]) -> Self {
        let test = std::env::current_exe().unwrap();
        let built = test
            .ancestors()
            .map(|folder| folder.join("examples").join("stub.exe"))
            .find(|stub| stub.is_file())
            .expect("build the stub example first");
        let folder = tempfile::tempdir().unwrap();
        let image = format!("rwtune-{name}-{}.exe", std::process::id());
        let exe = folder.path().join(&image);
        std::fs::copy(built, &exe).unwrap();
        let child = Command::new(&exe)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let control = WindowsProcesses::with_image(&image, Duration::from_millis(600));
        let deadline = Instant::now() + Duration::from_secs(20);
        let key = loop {
            let found = control.list().unwrap();
            if let Some(found) = found.iter().find(|p| p.window_title.is_some()) {
                break found.key;
            }
            assert!(Instant::now() < deadline, "timed out waiting for the stub");
            std::thread::sleep(Duration::from_millis(20));
        };
        Self {
            child,
            control,
            key,
            _folder: folder,
        }
    }

    fn title(&self) -> String {
        let found = self.control.list().unwrap();
        found[0].window_title.clone().unwrap()
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn tuning() -> WindowsTuning {
    WindowsTuning::new(&std::env::temp_dir())
}

#[test]
fn a_title_is_set_on_another_process() {
    let stub = Stub::start("title", &["--title", "Stub title"]);
    tuning().set_title(stub.key, "Stub title - fake").unwrap();
    assert_eq!(stub.title(), "Stub title - fake");
}

#[test]
fn a_hung_window_does_not_hold_up_the_scan() {
    let stub = Stub::start("hung", &["--title", "Stub title", "--hang"]);
    let start = Instant::now();
    assert!(tuning().set_title(stub.key, "new").is_err());
    let took = start.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(stub.title(), "Stub title");
}

#[test]
fn processors_can_be_limited_and_given_back() {
    let stub = Stub::start("cpus", &[]);
    let tuning = tuning();
    let cpus = tuning.cpus().unwrap();
    assert!(!cpus.is_empty());
    tuning.limit_cpus(stub.key, &[cpus[0].id]).unwrap();
    tuning.limit_cpus(stub.key, &[]).unwrap();
}

#[test]
fn a_process_without_sound_has_no_session() {
    let stub = Stub::start("audio", &[]);
    // A PC without sound hardware answers with an error, which is fine too.
    if let Ok(found) = tuning().audio(&[stub.key.pid]) {
        assert!(found.is_empty());
    }
}

#[test]
fn processor_time_moves_on() {
    let tuning = tuning();
    let (idle, total) = tuning.pc_times().unwrap();
    assert!(idle <= total);
    std::thread::sleep(Duration::from_millis(50));
    assert!(tuning.pc_times().unwrap().1 > total);
}

#[test]
fn the_muted_apps_are_kept_until_none_are_left() {
    let folder = tempfile::tempdir().unwrap();
    let tuning = WindowsTuning::new(folder.path());
    let apps = HashSet::from(["a|fake".to_owned(), "b|fake".to_owned()]);
    tuning.remember_muted(&apps);
    assert_eq!(WindowsTuning::new(folder.path()).muted_apps(), apps);
    tuning.remember_muted(&HashSet::new());
    assert!(tuning.muted_apps().is_empty());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}
