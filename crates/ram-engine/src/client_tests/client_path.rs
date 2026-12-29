//! The warning for a chosen client that cannot be used.

use super::*;

#[tokio::test]
async fn an_unusable_chosen_client_is_said_once_and_the_launch_goes_on() {
    let mut rig = Rig::new(true).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.launch.client_path = Some(rig.logs.path().join("RobloxPlayerBeta.exe"));
    settings.launch.client_path_accepted = true;
    rig.engine.set_settings(settings).await.unwrap();
    let (first, second) = (rig.first, rig.second);
    let mut all = rig.engine.events();
    rig.launch(first).await;
    rig.launcher.processes.running.lock().unwrap().clear();
    rig.engine.launch(vec![(second, place(1234))]).unwrap();
    while rig.launches() < 2 {
        tokio::task::yield_now().await;
    }
    let said = std::iter::from_fn(|| all.try_recv().ok()).filter(|event| {
        matches!(event, Event::Notice { message, .. }
            if message.starts_with("The chosen Roblox client"))
    });
    assert_eq!(said.count(), 1);
}
