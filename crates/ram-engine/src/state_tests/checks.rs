//! Long rate limits during a bulk check, and when a sign-in counts as old.

use ram_core::SessionHealth;

use super::*;

const DAY: u64 = 24 * 60 * 60;

fn limited(seconds: u64) -> ApiError {
    ApiError::RateLimited {
        retry_after: Some(std::time::Duration::from_secs(seconds)),
    }
}

#[tokio::test(start_paused = true)]
async fn a_long_wait_is_kept_and_an_absurd_one_is_capped_at_a_day() {
    for (asked, waited) in [(600, 600), (u64::MAX, DAY)] {
        let rig = Rig::new(2).await;
        rig.api.fail_next(limited(asked));
        let start = Instant::now();
        rig.engine.check_health(&rig.ids).await.unwrap();
        assert_eq!(start.elapsed().as_secs(), waited);
    }
}

#[tokio::test(start_paused = true)]
async fn a_long_wait_can_be_cancelled() {
    let rig = Rig::new(8).await;
    rig.api.fail_next(limited(600));
    let (engine, ids) = (rig.engine.clone(), rig.ids.clone());
    let start = Instant::now();
    let run = tokio::spawn(async move { engine.check_health(&ids).await });
    tokio::time::sleep(SECOND * 300).await;
    assert_eq!(rig.count("validate"), 3);
    rig.engine.cancel_checks();
    run.await.unwrap().unwrap();
    assert_eq!(start.elapsed().as_secs(), 300);
    assert_eq!(rig.count("validate"), 3);
}

#[tokio::test]
async fn a_sign_in_is_old_after_the_chosen_days_or_never() {
    let rig = Rig::new(1).await;
    rig.engine
        .edit_account(rig.ids[0], |a| {
            a.last_refresh_attempt = Some(NOW - time::Duration::days(25));
        })
        .await
        .unwrap();
    for (days, health) in [
        (Some(30), SessionHealth::Healthy),
        (Some(20), SessionHealth::Stale),
        (None, SessionHealth::Healthy),
    ] {
        let mut settings = rig.engine.settings().unwrap();
        settings.general.stale_days = days;
        rig.engine.set_settings(settings).await.unwrap();
        let found = rig.engine.check_one(rig.ids[0]).await.unwrap();
        assert_eq!(found, health, "{days:?}");
    }
}
