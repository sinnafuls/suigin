use ram_core::PlaceId;

use super::*;

#[test]
fn bad_entries_are_numbered_and_skipped_never_quoted() {
    let link = "https://www.roblox.com/games/7/x?privateServerLinkCode=FAKECODE";
    let text = format!("1234, nonsense\nhttps://www.roblox.com/games/55/Name; {link} 0");
    let (places, skipped) = places_in(&text);
    let ids: Vec<_> = places
        .iter()
        .map(|target| match target {
            JoinTarget::Place { place } | JoinTarget::PrivateServer { place, .. } => *place,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, [PlaceId(1234), PlaceId(55), PlaceId(7)]);
    let skipped = skipped.unwrap();
    assert!(skipped.starts_with("Entries 2, 5 "), "{skipped}");
    assert!(!skipped.contains("nonsense"));
    assert_eq!(places_in("  "), (Vec::new(), None));
}
