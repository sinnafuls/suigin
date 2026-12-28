use super::*;
use crate::account::PrivateCode;
use crate::schedule::ListOwner;

#[test]
fn whole_files_that_are_wrong_give_nothing() {
    let many = format!(
        r#"{{"version":1,"places":[{}]}}"#,
        vec![r#"{"place":1}"#; MOST_PLACES + 1].join(",")
    );
    for text in [
        "",
        "[]",
        r#"{"places":[]}"#,
        r#"{"version":2,"places":[]}"#,
        r#"{"version":1,"places":{}}"#,
        &many,
    ] {
        assert!(read(text).is_err(), "{:.60}", text);
    }
}

#[test]
fn wrong_entries_are_numbered_and_left_out() {
    for entry in [
        "7",
        "{}",
        r#"{"place":0}"#,
        r#"{"place":-1}"#,
        r#"{"place":"1"}"#,
        r#"{"place":1,"server":"nope"}"#,
        r#"{"place":1,"done":1}"#,
        r#"{"place":1,"link":"FAKE-LINK"}"#,
    ] {
        let text = format!(r#"{{"version":1,"places":[{{"place":5}},{entry}]}}"#);
        let read = read(&text).unwrap();
        assert_eq!(read.bad, [2], "{entry}");
        assert_eq!(read.places.len(), 1);
    }
}

#[test]
fn a_list_reads_back_as_it_was_written_without_join_codes() {
    let mut list = PlaceList::new(ListOwner::Global);
    list.wrap = true;
    let job = JobId(Uuid::from_u128(9));
    let entry = |target, done| PlaceEntry { target, done };
    list.places = vec![
        entry(JoinTarget::Place { place: PlaceId(1) }, true),
        entry(
            JoinTarget::PrivateServer {
                place: PlaceId(2),
                link_code: PrivateCode("FAKE-LINK".to_owned()),
                access_code: None,
            },
            false,
        ),
        entry(
            JoinTarget::Server {
                place: PlaceId(3),
                job,
            },
            false,
        ),
    ];
    let (text, left_out) = write(&list);
    assert_eq!(left_out, 1);
    assert!(!text.contains("FAKE-LINK"));
    let read = read(&text).unwrap();
    assert!(read.wrap && read.bad.is_empty());
    assert_eq!(
        read.places,
        [list.places[0].clone(), list.places[2].clone()]
    );
}
