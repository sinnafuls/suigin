use super::*;
use crate::PlaceId;

fn list(done: &[bool], at: usize, wrap: bool) -> PlaceList {
    let entry = |(n, &done): (usize, &bool)| PlaceEntry {
        target: JoinTarget::Place {
            place: PlaceId(n as u64 + 1),
        },
        done,
    };
    PlaceList {
        places: done.iter().enumerate().map(entry).collect(),
        at,
        wrap,
        ..PlaceList::new(ListOwner::Group("a".into()))
    }
}

#[test]
fn the_current_place() {
    let (no, yes) = (false, true);
    let cases = [
        (list(&[no, no], 0, false), Ok(0)),
        (list(&[yes, no], 0, false), Ok(1)),
        (list(&[no, no], 1, false), Ok(1)),
        (list(&[no, yes], 1, false), Err(ListEnd::Reached)),
        (list(&[no, yes], 1, true), Ok(0)),
        (list(&[no, no], 2, false), Err(ListEnd::Reached)),
        (list(&[no, no], 2, true), Ok(0)),
        (list(&[yes, yes], 0, true), Err(ListEnd::AllDone)),
        (list(&[], 0, false), Err(ListEnd::AllDone)),
    ];
    for (case, expected) in cases {
        assert_eq!(case.current(), expected, "{case:?}");
    }
}

#[test]
fn marks_skips_and_removals_keep_the_position() {
    let mut list = list(&[false, false, false], 0, false);
    list.skip();
    assert_eq!(list.current(), Ok(1));
    list.set_done(1, true);
    assert_eq!(list.current(), Ok(2));
    list.remove(0);
    assert_eq!(list.current(), Ok(1));
    list.set_done(0, false);
    assert_eq!(list.current(), Ok(0));
}

#[test]
fn which_states_may_be_switched_to_and_which_stop() {
    use StateKind as K;
    // State, may be switched to, stops the schedule when in play.
    let cases = [
        (K::Ok, true, false),
        (K::LaunchFailed, true, true),
        (K::Expired, false, true),
        (K::Moderated, false, true),
        (K::NeedsSecurityCheck, false, true),
        (K::Done, false, false),
    ];
    for (state, to, stops) in cases {
        assert_eq!(may_switch_to(state), to, "{state:?}");
        assert_eq!(stops_schedule(state).is_some(), stops, "{state:?}");
    }
}

#[test]
fn nothing_is_on_by_default() {
    assert!(!GroupSwitch::default().enabled);
    assert_eq!(GroupSwitch::default().hours, 5);
    assert!(!Schedules::default().any_enabled());
}
