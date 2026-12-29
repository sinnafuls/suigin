//! When the launcher may touch Roblox's local files.

use ram_core::privacy::FileClean;

use super::*;
use crate::testing::FakeEnv;

fn rig(hold: bool) -> (FakeEnv, PathBuf, WindowsLauncher) {
    let env = FakeEnv::new();
    let folder = env.path().join(r"Roblox\LocalStorage");
    std::fs::create_dir_all(&folder).unwrap();
    let cookies = folder.join("RobloxCookies.dat");
    std::fs::write(&cookies, "FAKE").unwrap();
    let settings = LaunchSettings {
        hold_client_cookie_file: hold,
        ..LaunchSettings::default()
    };
    let launcher = WindowsLauncher::with_env(Arc::new(env.clone()), settings);
    (env, cookies, launcher)
}

#[test]
fn nothing_is_touched_while_roblox_runs_or_starts() {
    let (_env, cookies, launcher) = rig(false);
    let clean = |open| launcher.clean_traces(true, &move || open);
    assert_eq!(clean(RobloxOpen::Client), CleanOutcome::ClientOpen);
    assert_eq!(clean(RobloxOpen::Tray), CleanOutcome::TrayOpen);
    let starting = launcher.settings_file.try_read().unwrap();
    assert_eq!(clean(RobloxOpen::Nothing), CleanOutcome::Busy);
    drop(starting);
    assert_eq!(std::fs::read(&cookies).unwrap(), b"FAKE");
    assert!(matches!(clean(RobloxOpen::Nothing), CleanOutcome::Done(_)));
    assert_eq!(std::fs::read(&cookies).unwrap(), b"");
}

#[test]
fn the_hold_yields_only_to_a_cleanup_that_happens() {
    let (_env, cookies, launcher) = rig(true);
    launcher.clean_traces(false, &|| RobloxOpen::Client);
    assert!(std::fs::write(&cookies, "x").is_err(), "still held");
    let CleanOutcome::Done(report) = launcher.clean_traces(false, &|| RobloxOpen::Nothing) else {
        panic!("not cleaned");
    };
    assert_eq!(report.cookies, FileClean::Cleaned);
    assert!(std::fs::write(&cookies, "x").is_err(), "held again");
    assert_eq!(std::fs::read(&cookies).unwrap(), b"");
}
