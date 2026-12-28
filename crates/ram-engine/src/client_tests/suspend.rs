//! Suspending a client right after it was started.

use std::time::Duration as Span;

use ram_core::clock::Now;

use super::*;

async fn suspending(seconds: u64) -> Rig {
    let rig = Rig::new(true).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.launch.suspend_after_launch = Some(Span::from_secs(seconds));
    rig.engine.set_settings(settings).await.unwrap();
    rig
}

fn calls(rig: &Rig) -> Vec<(ProcessKey, bool)> {
    rig.processes.frozen.lock().unwrap().clone()
}

async fn pause(seconds: u64) {
    tokio::time::sleep(Span::from_secs(seconds)).await;
}

#[tokio::test(start_paused = true)]
async fn each_launch_is_suspended_once_and_resumed_after_the_time() {
    let mut rig = suspending(10).await;
    let client = rig.launch(rig.first).await;
    pause(5).await;
    assert_eq!(calls(&rig), [(client, true)]);
    pause(6).await;
    assert_eq!(calls(&rig), [(client, true), (client, false)]);
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(calls(&rig).len(), 2);
}

#[tokio::test(start_paused = true)]
async fn closing_resumes_first_and_an_ended_client_is_left_alone() {
    let mut rig = suspending(10).await;
    let first = rig.launch(rig.first).await;
    rig.engine.close_client(first).await.unwrap();
    assert_eq!(calls(&rig), [(first, true), (first, false)]);
    let second = rig.launch(rig.second).await;
    rig.kill(second);
    pause(60).await;
    assert_eq!(calls(&rig)[2..], [(second, true)]);
}

#[tokio::test(start_paused = true)]
async fn a_frozen_client_is_not_closed_as_hung() {
    let mut rig = suspending(30).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.enabled = true;
    settings.watch.close_not_responding = true;
    settings.watch.scan_interval = Span::from_secs(600);
    rig.engine.set_settings(settings).await.unwrap();
    let client = rig.launch(rig.first).await;
    for sample in rig.processes.running.lock().unwrap().iter_mut() {
        sample.responding = Some(false);
    }
    rig.engine.scan(NOW).await.unwrap();
    assert!(rig.processes.closed.lock().unwrap().is_empty());
    assert_eq!(calls(&rig), [(client, true)]);
}

#[tokio::test(start_paused = true)]
async fn a_client_that_is_not_resumed_stays_excused_and_is_tried_again() {
    let mut rig = suspending(10).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.enabled = true;
    settings.watch.close_not_responding = true;
    settings.watch.scan_interval = Span::from_secs(600);
    rig.engine.set_settings(settings).await.unwrap();
    let client = rig.launch(rig.first).await;
    for sample in rig.processes.running.lock().unwrap().iter_mut() {
        sample.responding = Some(false);
    }
    *rig.processes.resume_fails.lock().unwrap() = true;
    pause(11).await;
    rig.notices();
    let mut said = Vec::new();
    for seconds in [0, 600, 1200] {
        let now = Now {
            steady: Span::from_secs(seconds),
            local: NOW,
        };
        rig.engine.scan(now).await.unwrap();
        said.extend(rig.notices());
    }
    assert!(rig.processes.closed.lock().unwrap().is_empty());
    let told = said.iter().filter(|n| n.contains("could not be resumed"));
    assert_eq!(told.count(), 1, "{said:?}");

    // Closing the app tries once more, without waiting for a scan.
    *rig.processes.resume_fails.lock().unwrap() = false;
    rig.engine.close().await.unwrap();
    assert_eq!(calls(&rig), [(client, true), (client, false)]);
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(calls(&rig), [(client, true), (client, false)]);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_suspended_unless_asked_for() {
    let mut rig = Rig::new(true).await;
    rig.launch(rig.first).await;
    assert!(calls(&rig).is_empty());
}

#[test]
fn stopping_the_program_resumes_what_is_still_frozen() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (rig, client) = runtime.block_on(async {
        let mut rig = suspending(30).await;
        let client = rig.launch(rig.first).await;
        (rig, client)
    });
    drop(runtime);
    assert_eq!(calls(&rig), [(client, true), (client, false)]);
}
