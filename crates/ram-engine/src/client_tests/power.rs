use std::sync::atomic::{AtomicBool, Ordering};

use ram_core::power::{PowerControl, Wake};

use super::*;

#[derive(Default)]
struct FakePower {
    asked: Mutex<Vec<Wake>>,
    refuses: AtomicBool,
}

impl PowerControl for FakePower {
    fn keep(&self, wake: Wake) -> bool {
        self.asked.lock().unwrap().push(wake);
        !self.refuses.load(Ordering::SeqCst)
    }
}

impl FakePower {
    fn asked(&self) -> Vec<Wake> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

async fn awake(rig: &Rig, on: bool, accepted: bool, screen: bool) {
    let mut settings = rig.engine.settings().unwrap();
    settings.power.keep_awake = on;
    settings.power.notice_accepted = accepted;
    settings.power.keep_screen_on = screen;
    rig.engine.set_settings(settings).await.unwrap();
}

async fn watched() -> (Rig, Arc<FakePower>) {
    let rig = Rig::new(false).await;
    let power = Arc::new(FakePower::default());
    rig.engine.stay_awake_with(power.clone());
    (rig, power)
}

#[tokio::test]
async fn nothing_is_asked_while_off_or_without_the_notice() {
    let (mut rig, power) = watched().await;
    rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    awake(&rig, true, false, true).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.close().await.unwrap();
    assert_eq!(power.asked(), []);
}

#[tokio::test]
async fn it_is_held_while_a_client_runs_and_released_after() {
    let (mut rig, power) = watched().await;
    awake(&rig, true, true, false).await;
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(power.asked(), [], "idle");

    let process = rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(power.asked(), [Wake::System]);

    awake(&rig, true, true, true).await;
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(power.asked(), [Wake::SystemAndScreen]);

    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(power.asked(), [Wake::Released]);
}

#[tokio::test]
async fn closing_and_turning_it_off_release_it() {
    let (mut rig, power) = watched().await;
    awake(&rig, true, true, false).await;
    rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.close().await.unwrap();
    assert_eq!(power.asked(), [Wake::System, Wake::Released]);

    rig.engine.scan(NOW).await.unwrap();
    awake(&rig, false, true, false).await;
    assert_eq!(power.asked(), [Wake::System, Wake::Released]);
}

#[tokio::test]
async fn a_refused_request_is_made_again() {
    let (mut rig, power) = watched().await;
    power.refuses.store(true, Ordering::SeqCst);
    awake(&rig, true, true, false).await;
    rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    power.asked();
    power.refuses.store(false, Ordering::SeqCst);
    rig.engine.scan(NOW).await.unwrap();
    rig.engine.scan(NOW).await.unwrap();
    assert_eq!(power.asked(), [Wake::System]);
}

#[tokio::test]
async fn a_refusal_is_said_once() {
    let (mut rig, power) = watched().await;
    power.refuses.store(true, Ordering::SeqCst);
    awake(&rig, true, true, false).await;
    // The rig's own receiver is drained by each launch.
    let mut events = rig.engine.events();
    let process = rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    rig.kill(process);
    rig.engine.scan(NOW).await.unwrap();
    rig.launch(rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    let said = std::iter::from_fn(|| events.try_recv().ok()).filter(
        |event| matches!(event, Event::Notice { message, .. } if message.contains("stay awake")),
    );
    assert_eq!(said.count(), 1);
}
