//! The least time between two launches of one account.

use super::*;

const MINUTE: Duration = Duration::from_secs(60);

#[tokio::test(start_paused = true)]
async fn an_early_launch_waits_says_so_and_lets_others_pass() {
    let stages = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&stages);
    let sink: EventSink = Arc::new(move |event| {
        if let Event::Launch { account, stage } = event {
            seen.lock().unwrap().push((account, stage));
        }
    });
    let queue = LaunchQueue::new(Duration::ZERO, Duration::ZERO, sink);
    queue.set_gap(Some(10 * MINUTE));
    let start = Instant::now();
    let times = Arc::new(Mutex::new(Vec::new()));
    let add = |account: AccountId| {
        let times = Arc::clone(&times);
        queue.enqueue(account, move |_| {
            times.lock().unwrap().push((account, start.elapsed()));
            async { Ok(None) }
        });
    };
    let (first, second) = (AccountId::random(), AccountId::random());

    add(first);
    tokio::time::sleep(MINUTE).await;
    assert!(!queue.starts_at_once(first));
    add(first);
    add(second);
    tokio::time::sleep(MINUTE).await;
    let held = stages.lock().unwrap().iter().any(|(id, stage)| {
        *id == first
            && matches!(
                stage,
                LaunchStage::Waiting {
                    rate_limited: false,
                    ..
                }
            )
    });
    assert!(held, "the wait was not announced");
    tokio::time::sleep(20 * MINUTE).await;

    let times = times.lock().unwrap();
    assert_eq!(times.len(), 3, "a launch was dropped");
    assert_eq!(times[1], (second, MINUTE));
    assert_eq!(times[2], (first, 10 * MINUTE));
}
