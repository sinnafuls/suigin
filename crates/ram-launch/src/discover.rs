//! Finding the installed client and the registered protocol handler.

use std::path::{Component, Path, PathBuf, Prefix};
use std::time::SystemTime;

use crate::env::{Environment, Hive};
use crate::win;

pub(crate) const CLIENT_EXE: &str = "RobloxPlayerBeta.exe";

const ENVIRONMENT_KEY: &str = r"Software\ROBLOX Corporation\Environments\roblox-player";
const HANDLER_KEY: &str = r"Software\Classes\roblox-player\shell\open\command";
const HIVES: [Hive; 2] = [Hive::CurrentUser, Hive::LocalMachine];
const VERSION_ROOTS: [&str; 5] = [
    "Roblox",
    "Bloxstrap",
    "Fishstrap",
    "Froststrap",
    "Voidstrap",
];

/// The registered `roblox-player` command.
pub(crate) struct Handler {
    pub exe: PathBuf,
    /// The rest of the command line, usually `%1`.
    pub arguments: String,
}

/// The first handler whose program still exists.
pub(crate) fn handler(env: &dyn Environment) -> Option<Handler> {
    HIVES.into_iter().find_map(|hive| {
        let command = env.registry(hive, HANDLER_KEY, "")?;
        let (exe, arguments) = split_command(&command)?;
        exe.is_file().then(|| Handler {
            exe,
            arguments: arguments.to_owned(),
        })
    })
}

fn split_command(command: &str) -> Option<(PathBuf, &str)> {
    let command = command.trim();
    let (exe, rest) = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split_once('"')?
    } else {
        // Unquoted paths may contain spaces, so cut after the extension.
        let end = command.to_ascii_lowercase().find(".exe")? + ".exe".len();
        command.split_at(end)
    };
    Some((PathBuf::from(exe), rest.trim()))
}

/// A registry entry is only believed when it names a client that is there.
/// The Store build cannot be started with a launch URI.
fn usable(exe: &Path) -> bool {
    let is_client = exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(CLIENT_EXE));
    let is_store = exe
        .components()
        .any(|part| part.as_os_str().eq_ignore_ascii_case("WindowsApps"));
    is_client && !is_store && exe.is_file()
}

/// An absolute path on a disk of this PC, not on a share.
fn on_this_pc(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            path.is_absolute() && !win::is_network_drive(letter)
        }
        _ => false,
    }
}

/// Whether a program the user names can be started as the client: an existing
/// `RobloxPlayerBeta.exe` on this PC, links followed.
pub fn usable_client(path: &Path) -> bool {
    // As written first, so that a share is never contacted.
    on_this_pc(path) && usable(path) && path.canonicalize().is_ok_and(|real| on_this_pc(&real))
}

/// `chosen` when it can be used, else the client found on this PC.
pub(crate) fn client_or(env: &dyn Environment, chosen: Option<&Path>) -> Option<PathBuf> {
    let chosen = chosen.filter(|path| usable_client(path));
    chosen.map(Path::to_owned).or_else(|| client(env))
}

/// The client to start directly.
pub(crate) fn client(env: &dyn Environment) -> Option<PathBuf> {
    let recorded = HIVES.into_iter().find_map(|hive| {
        let exe = PathBuf::from(env.registry(hive, ENVIRONMENT_KEY, "clientExe")?);
        usable(&exe).then_some(exe)
    });
    recorded
        .or_else(|| {
            handler(env)
                .map(|handler| handler.exe)
                .filter(|exe| usable(exe))
        })
        .or_else(|| newest_installed(env))
}

/// Newest by the client's own time stamp: writing `ClientSettings` changes the
/// folder's.
fn newest_installed(env: &dyn Environment) -> Option<PathBuf> {
    let base = env.local_app_data()?;
    VERSION_ROOTS
        .iter()
        .filter_map(|root| std::fs::read_dir(base.join(root).join("Versions")).ok())
        .flatten()
        .filter_map(|entry| {
            let exe = entry.ok()?.path().join(CLIENT_EXE);
            let meta = exe.metadata().ok().filter(|meta| meta.is_file())?;
            Some((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), exe))
        })
        .max()
        .map(|(_, exe)| exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeEnv;

    #[test]
    fn newest_folder_that_really_has_the_client_wins() {
        let env = FakeEnv::new();
        env.install("Roblox", "version-old", 100);
        let newest = env.install("Fishstrap", "version-new", 200);
        std::fs::create_dir_all(env.path().join(r"Roblox\Versions\version-empty")).unwrap();
        assert_eq!(client(&env), Some(newest));
    }

    #[test]
    fn registry_beats_newer_folders_and_stale_entries_are_skipped() {
        let env = FakeEnv::new();
        let registered = env.install("Roblox", "version-a", 100);
        let newer = env.install("Roblox", "version-b", 200);
        let gone = env.path().join("gone").join(CLIENT_EXE);
        env.set(Hive::CurrentUser, ENVIRONMENT_KEY, "clientExe", &gone);
        env.set_handler(Hive::CurrentUser, &format!("\"{}\" %1", gone.display()));
        env.set_handler(
            Hive::LocalMachine,
            &format!("\"{}\" %1", registered.display()),
        );
        assert_eq!(client(&env), Some(registered.clone()));

        std::fs::remove_file(&registered).unwrap();
        assert_eq!(client(&env), Some(newer.clone()));

        env.set(Hive::LocalMachine, ENVIRONMENT_KEY, "clientExe", &newer);
        assert_eq!(client(&env), Some(newer));
    }

    #[test]
    fn a_bootstrapper_handler_is_not_the_client() {
        let env = FakeEnv::new();
        let bootstrapper = env.path().join("My Strap.exe");
        std::fs::write(&bootstrapper, b"x").unwrap();
        env.set_handler(
            Hive::CurrentUser,
            &format!("{} -player %1", bootstrapper.display()),
        );
        let found = handler(&env).unwrap();
        assert_eq!(found.exe, bootstrapper);
        assert_eq!(found.arguments, "-player %1");
        assert_eq!(client(&env), None);
    }

    #[test]
    fn a_chosen_client_comes_first_only_when_usable() {
        let env = FakeEnv::new();
        let found = env.install("Roblox", "version-a", 200);
        let chosen = env.path().join("Own").join(CLIENT_EXE);
        std::fs::create_dir_all(chosen.parent().unwrap()).unwrap();
        assert_eq!(
            client_or(&env, Some(&chosen)),
            Some(found.clone()),
            "missing"
        );
        std::fs::write(&chosen, b"x").unwrap();
        assert_eq!(client_or(&env, Some(&chosen)), Some(chosen.clone()));
        let other = chosen.with_file_name("Other.exe");
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(client_or(&env, Some(&other)), Some(found));
        for bad in [
            r"RobloxPlayerBeta.exe",
            r"C:RobloxPlayerBeta.exe",
            r"\\FAKE-HOST\share\RobloxPlayerBeta.exe",
            r"\\?\UNC\FAKE-HOST\share\RobloxPlayerBeta.exe",
        ] {
            assert!(!usable_client(Path::new(bad)), "{bad}");
        }
    }

    #[test]
    fn store_build_is_ignored() {
        let env = FakeEnv::new();
        let store = env.path().join("WindowsApps").join(CLIENT_EXE);
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::write(&store, b"x").unwrap();
        env.set(Hive::CurrentUser, ENVIRONMENT_KEY, "clientExe", &store);
        assert_eq!(client(&env), None);
    }
}
