//! A fake PC in a temporary folder, with the stub program as its client.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::env::{Environment, Hive};

type Registry = HashMap<(Hive, String, String), String>;

#[derive(Clone)]
pub(crate) struct FakeEnv {
    folder: Arc<Folder>,
    registry: Arc<Mutex<Registry>>,
}

struct Folder(PathBuf);

/// A stub that is still exiting keeps its file locked, so removal is retried.
impl Drop for Folder {
    fn drop(&mut self) {
        for _ in 0..500 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Environment for FakeEnv {
    fn registry(&self, hive: Hive, key: &str, name: &str) -> Option<String> {
        let entry = (hive, key.to_owned(), name.to_owned());
        self.registry.lock().unwrap().get(&entry).cloned()
    }

    fn local_app_data(&self) -> Option<PathBuf> {
        Some(self.path().to_owned())
    }
}

/// `examples/launch_stub.rs`, which `cargo test` builds into the `examples`
/// folder of the profile. How deep below that the test lies depends on Cargo's
/// version.
fn stub() -> PathBuf {
    let test = std::env::current_exe().unwrap();
    test.ancestors()
        .map(|folder| folder.join("examples").join("launch_stub.exe"))
        .find(|stub| stub.is_file())
        .expect("build the launch_stub example first")
}

impl FakeEnv {
    pub(crate) fn new() -> Self {
        Self {
            folder: Arc::new(Folder(tempfile::tempdir().unwrap().keep())),
            registry: Arc::default(),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.folder.0
    }

    pub(crate) fn set(&self, hive: Hive, key: &str, name: &str, value: impl AsRef<Path>) {
        self.registry.lock().unwrap().insert(
            (hive, key.to_owned(), name.to_owned()),
            value.as_ref().to_str().unwrap().to_owned(),
        );
    }

    pub(crate) fn set_handler(&self, hive: Hive, command: &str) {
        let key = r"Software\Classes\roblox-player\shell\open\command";
        self.set(hive, key, "", command);
    }

    pub(crate) fn stub_at(&self, folder: &str, name: &str) -> PathBuf {
        let folder = self.path().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join(name);
        std::fs::copy(stub(), &exe).unwrap();
        exe
    }

    /// A client in a version folder, stamped `age` seconds after the epoch.
    pub(crate) fn install(&self, root: &str, version: &str, age: u64) -> PathBuf {
        let folder = format!(r"{root}\Versions\{version}");
        let exe = self.stub_at(&folder, crate::discover::CLIENT_EXE);
        std::fs::File::options()
            .write(true)
            .open(&exe)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(age))
            .unwrap();
        exe
    }

    /// Makes the stub stay alive until [`StopStub`] drops.
    pub(crate) fn hang(&self, exe: &Path) {
        std::fs::write(exe.with_extension("hang"), "").unwrap();
    }

    fn settings_path(&self) -> PathBuf {
        self.path().join(r"Roblox\GlobalBasicSettings_13.xml")
    }

    pub(crate) fn write_settings(&self, xml: &str) {
        std::fs::create_dir_all(self.settings_path().parent().unwrap()).unwrap();
        std::fs::write(self.settings_path(), xml).unwrap();
    }

    pub(crate) fn settings(&self) -> String {
        std::fs::read_to_string(self.settings_path()).unwrap()
    }

    pub(crate) fn write_log(&self, name: &str, text: &str) {
        let folder = self.path().join(r"Roblox\logs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(name), text).unwrap();
    }
}

/// Waits for the stub to report what it was started with.
pub(crate) fn received_arguments(exe: &Path) -> Vec<String> {
    let report = exe.with_extension("args");
    // Waits on another process, so only real time will do.
    for _ in 0..1000 {
        if let Ok(text) = std::fs::read_to_string(&report) {
            return text.lines().map(str::to_owned).collect();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Vec::new()
}

/// Lets a hanging stub exit.
pub(crate) struct StopStub(pub PathBuf);

impl Drop for StopStub {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.with_extension("hang"));
    }
}

/// A child that is alive until the returned value drops.
pub(crate) fn spawn_waiting_stub(env: &FakeEnv) -> (StopStub, Child) {
    let exe = env.stub_at("child", "child.exe");
    env.hang(&exe);
    // Inherits every inheritable handle, as any child of the app would.
    let child = Command::new(&exe).spawn().unwrap();
    received_arguments(&exe);
    (StopStub(exe), child)
}
