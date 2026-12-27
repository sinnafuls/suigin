//! Where Windows says things are. Tests replace it with a fake.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Hive {
    CurrentUser,
    LocalMachine,
}

pub(crate) trait Environment: Send + Sync {
    /// A string value. An empty `name` is the key's default value.
    fn registry(&self, hive: Hive, key: &str, name: &str) -> Option<String>;
    fn local_app_data(&self) -> Option<PathBuf>;
}

/// The real PC. Only reads.
pub(crate) struct Windows;

impl Environment for Windows {
    fn registry(&self, hive: Hive, key: &str, name: &str) -> Option<String> {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

        let root = RegKey::predef(match hive {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        });
        root.open_subkey(key).ok()?.get_value(name).ok()
    }

    fn local_app_data(&self) -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }
}
