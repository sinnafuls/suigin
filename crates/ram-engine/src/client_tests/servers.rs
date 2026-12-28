//! Picking a server: pacing, full servers and the fallback.

use std::time::Duration as Span;

use ram_core::ApiError;
use ram_core::roblox::GameServer;

use super::*;

fn server(n: u128, playing: u32) -> GameServer {
    GameServer {
        job: JobId(uuid::Uuid::from_u128(n)),
        playing,
        max_players: 10,
        ping_ms: None,
        fps: None,
        player_tokens: Vec::new(),
    }
}

async fn shuffling() -> Rig {
    let rig = Rig::new(true).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.launch.shuffle_server = true;
    settings.launch.shuffle_pages = 3;
    settings.launch.delay = Span::from_secs(8);
    rig.engine.set_settings(settings).await.unwrap();
    rig
}

fn calls(rig: &Rig) -> usize {
    let calls = rig.api.calls.lock().unwrap();
    calls.iter().filter(|c| **c == "servers").count()
}

fn notices(rig: &mut Rig) -> usize {
    let mut count = 0;
    while let Ok(event) = rig.events.try_recv() {
        count += usize::from(matches!(
            &event,
            Event::Notice { message, .. } if message.starts_with("No server could be picked")
        ));
    }
    count
}

async fn until_launched(rig: &Rig, count: usize) {
    while rig.launches() < count {
        tokio::time::sleep(Span::from_millis(100)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn pages_are_bounded_and_spaced_by_the_queue_delay() {
    let rig = shuffling().await;
    *rig.api.servers.lock().unwrap() = vec![server(1, 10), server(2, 4)];
    *rig.api.more_pages.lock().unwrap() = 20;
    let began = tokio::time::Instant::now();
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    until_launched(&rig, 1).await;
    assert_eq!(calls(&rig), 3);
    assert!(began.elapsed() >= Span::from_secs(16));
    let target = rig.launcher.targets.lock().unwrap()[0].clone();
    let open = JoinTarget::Server {
        place: PlaceId(1234),
        job: server(2, 4).job,
    };
    assert_eq!(target, open, "a full server was picked");
}

#[tokio::test(start_paused = true)]
async fn a_rate_limit_is_waited_out_and_the_fallback_is_said_once() {
    let mut rig = shuffling().await;
    rig.api.fail_next(ApiError::RateLimited {
        retry_after: Some(Span::from_secs(30)),
    });
    let began = tokio::time::Instant::now();
    rig.engine.launch(vec![(rig.first, place(1234))]).unwrap();
    until_launched(&rig, 1).await;
    assert!(began.elapsed() >= Span::from_secs(30));
    rig.engine.launch(vec![(rig.second, place(1234))]).unwrap();
    until_launched(&rig, 2).await;
    let targets = rig.launcher.targets.lock().unwrap().clone();
    assert_eq!(targets, [place(1234), place(1234)]);
    assert_eq!(notices(&mut rig), 1);
}
