//! The beta experience ban check before a launch.

use std::time::Duration as Span;

use ram_core::StateKind;

use super::*;

async fn checking() -> Rig {
    let rig = Rig::new(true).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.launch.check_experience_ban = true;
    rig.engine.set_settings(settings).await.unwrap();
    rig
}

fn asked(rig: &Rig) -> usize {
    let calls = rig.api.calls.lock().unwrap();
    calls.iter().filter(|c| **c == "experience_ban").count()
}

async fn wait(seconds: u64) {
    tokio::time::sleep(Span::from_secs(seconds)).await;
}

#[tokio::test(start_paused = true)]
async fn nothing_is_asked_unless_turned_on() {
    let mut rig = Rig::new(true).await;
    rig.launch(rig.first).await;
    assert_eq!(asked(&rig), 0);
}

#[tokio::test(start_paused = true)]
async fn a_ban_stops_the_launch_of_that_game_and_is_not_asked_again_soon() {
    let mut rig = checking().await;
    *rig.api.banned.lock().unwrap() = Some("Fake reason".to_owned());
    for _ in 0..2 {
        rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
        let LaunchStage::Failed { message, .. } = rig.outcome(rig.first).await else {
            panic!("a banned account was launched");
        };
        assert!(message.contains("This experience has banned"), "{message}");
        wait(10).await;
    }
    assert_eq!((asked(&rig), rig.launches()), (1, 0));
    let accounts = rig.engine.accounts().unwrap();
    let account = accounts.iter().find(|a| a.id == rig.first).unwrap();
    assert_eq!(
        account.state.kind,
        StateKind::LaunchFailed,
        "not restricted"
    );

    wait(600).await;
    *rig.api.banned.lock().unwrap() = None;
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Started { .. }
    ));
    assert_eq!(asked(&rig), 2);
}

#[tokio::test(start_paused = true)]
async fn a_rate_limited_check_lets_launches_go_on_and_backs_off() {
    let mut rig = checking().await;
    *rig.api.ban_limit.lock().unwrap() = Some(Span::from_secs(300));
    rig.launch(rig.first).await;
    rig.launch(rig.second).await;
    assert_eq!(asked(&rig), 1);
    assert_eq!(rig.launches(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_ban_turns_the_groups_switch_off() {
    let mut rig = checking().await;
    rig.engine
        .edit_account(rig.first, |a| a.saved_target = Some(place(1234)))
        .await
        .unwrap();
    rig.engine
        .set_group_switch("Default", true, 5)
        .await
        .unwrap();
    *rig.api.banned.lock().unwrap() = Some(String::new());
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Failed { .. }
    ));
    wait(1).await;
    let kept = rig.engine.schedules().unwrap();
    assert!(!kept.switch("Default").unwrap().enabled);
    assert_eq!(rig.launches(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_challenged_ban_check_stops_the_launch() {
    let mut rig = checking().await;
    *rig.api.ban_challenge.lock().unwrap() = true;
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    assert!(matches!(
        rig.outcome(rig.first).await,
        LaunchStage::Failed { .. }
    ));
    assert_eq!(rig.launches(), 0);
    let accounts = rig.engine.accounts().unwrap();
    let account = accounts.iter().find(|a| a.id == rig.first).unwrap();
    assert_eq!(account.state.kind, StateKind::NeedsSecurityCheck);
}
