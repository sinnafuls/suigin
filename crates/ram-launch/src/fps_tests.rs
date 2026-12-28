//! A client writes the settings file when it closes, so a capped value can come
//! back after it was restored.

use super::tests::XML;
use super::*;
use crate::testing::FakeEnv;

fn setup() -> (FakeEnv, Paths) {
    let env = FakeEnv::new();
    let paths = Paths::under(env.path());
    env.write_settings(XML);
    (env, paths)
}

fn read(paths: &Paths) -> String {
    std::fs::read_to_string(&paths.settings).unwrap()
}

fn with(value: &str) -> String {
    XML.replace(">-1<", &format!(">{value}<"))
}

#[test]
fn a_cap_written_back_on_exit_is_restored_when_no_client_runs() {
    let (env, paths) = setup();
    drop(AppliedCap::apply(&paths, 30).unwrap());
    assert_eq!(read(&paths), XML);
    // Kept until the client is gone.
    assert!(paths.journal.exists());
    // It closes, writing what it ran with.
    env.write_settings(&with("30"));
    finish(&paths).unwrap();
    assert_eq!(read(&paths), XML);
    assert!(!paths.journal.exists());
}

#[test]
fn a_value_the_user_chose_is_left_alone() {
    let (env, paths) = setup();
    drop(AppliedCap::apply(&paths, 30).unwrap());
    env.write_settings(&with("144"));
    finish(&paths).unwrap();
    assert_eq!(read(&paths), with("144"));
    assert!(!paths.journal.exists());
}

#[test]
fn a_restart_of_suigin_still_restores() {
    let (env, paths) = setup();
    drop(AppliedCap::apply(&paths, 30).unwrap());
    env.write_settings(&with("30"));
    // What a new run does first, with the client possibly still running.
    recover(&paths).unwrap();
    assert_eq!(read(&paths), XML);
    env.write_settings(&with("30"));
    finish(&paths).unwrap();
    assert_eq!(read(&paths), XML);
}

#[test]
fn every_cap_of_several_launches_counts_as_ours() {
    let (env, paths) = setup();
    drop(AppliedCap::apply(&paths, 30).unwrap());
    env.write_settings(&with("30"));
    // The next launch must not take the written-back cap for the user's value.
    drop(AppliedCap::apply(&paths, 60).unwrap());
    assert_eq!(read(&paths), XML);
    env.write_settings(&with("30"));
    finish(&paths).unwrap();
    assert_eq!(read(&paths), XML);
}

#[test]
fn a_later_write_back_restores_what_the_user_chose_meanwhile() {
    let (env, paths) = setup();
    drop(AppliedCap::apply(&paths, 30).unwrap());
    env.write_settings(&with("144"));
    recover(&paths).unwrap();
    env.write_settings(&with("30"));
    finish(&paths).unwrap();
    assert_eq!(read(&paths), with("144"));
}
