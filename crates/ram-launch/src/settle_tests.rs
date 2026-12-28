//! When the launcher gives the settings file back for good.

use std::sync::atomic::Ordering;

use super::*;
use crate::fps::tests::XML;
use crate::testing::FakeEnv;

#[test]
fn the_journal_is_kept_until_no_client_runs() {
    let env = FakeEnv::new();
    env.write_settings(XML);
    let launcher = WindowsLauncher::with_env(Arc::new(env.clone()), LaunchSettings::default());
    let paths = fps::Paths::under(env.path());
    let capped = XML.replace(">-1<", ">30<");
    drop(AppliedCap::apply(&paths, 30).unwrap());

    env.write_settings(&capped);
    launcher.settle(true);
    assert_eq!(env.settings(), XML);
    assert!(paths.journal.exists());

    // A launch since the last look may have a client that was not seen.
    launcher.launched.store(true, Ordering::SeqCst);
    launcher.settle(false);
    assert!(paths.journal.exists());

    env.write_settings(&capped);
    launcher.settle(false);
    assert_eq!(env.settings(), XML);
    assert!(!paths.journal.exists());
}
