//! An app that fell behind on events.

use super::*;

#[test]
fn a_lagged_app_forgets_no_cancellation() {
    let mut rig = Rig::new(true);
    rig.engine.set_queue_paused(true).unwrap();
    rig.launch(&[0, 1, 2]);
    rig.wait(|app| app.stages.len() == 3);
    let (first, second, third) = (rig.id(0), rig.id(1), rig.id(2));
    let place = JoinTarget::Place {
        place: PlaceId(1234),
    };
    {
        let _inside = rig.runtime.enter();
        rig.engine.cancel_launch(second).unwrap();
        rig.engine.cancel_launch(third).unwrap();
        // More than the 1024 events the engine keeps, before the app reads any.
        for _ in 0..600 {
            rig.engine.cancel_launch(first).unwrap();
            rig.engine.launch(vec![(first, place.clone())]).unwrap();
        }
    }
    rig.settle();

    assert_eq!(
        rig.app().stages.keys().copied().collect::<Vec<_>>(),
        [first]
    );
    // Gone or cancelled, but no longer shown as waiting.
    for account in [second, third] {
        let stage = rig.app().running.stage_of(account);
        assert!(
            stage.is_none_or(ram_core::LaunchStage::is_final),
            "{stage:?}"
        );
    }
}
