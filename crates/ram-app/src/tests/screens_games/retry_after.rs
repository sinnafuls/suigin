//! A nonsense `Retry-After` on the Games page.

use super::*;

fn absurd() -> ApiError {
    ApiError::RateLimited {
        retry_after: Some(Duration::from_secs(u64::MAX)),
    }
}

#[test]
fn an_absurd_retry_after_does_not_crash_the_search() {
    let (mut rig, _) = rig();
    rig.api.fail_next(absurd());
    rig.app().open_page(Page::Games);
    "fake".clone_into(&mut rig.app().games.query);
    rig.app().search_games();
    rig.settle();
    assert!(rig.shows("Try again"));
}

#[test]
fn an_absurd_retry_after_does_not_crash_the_game_page() {
    let (mut rig, _) = rig();
    rig.api.fail_next(absurd());
    rig.app().open_page(Page::Games);
    rig.app().show_game(PlaceId(7001), GameTab::Servers);
    rig.turn();
    rig.settle();
}
