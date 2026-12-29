//! Saving what the launch bar holds under a name.

use egui::accesskit::Role;
use ram_core::PlaceId;
use ram_core::account::{JoinTarget, PrivateCode};

use super::*;

#[test]
fn a_typed_private_server_is_saved_by_name_without_being_shown() {
    let mut rig = Rig::new();
    rig.app().launch.game = "7".to_owned();
    rig.app().launch.server = "FAKE-LINK-CODE".to_owned();
    rig.click("Favourite and recent games");
    rig.click("Save as favourite\u{2026}");
    assert!(!rig.shows("FAKE-LINK-CODE"));
    rig.harness
        .get_by_role_and_label(Role::Button, "Add")
        .click();
    rig.harness.step();
    rig.harness.step();
    rig.settle();

    let saved = rig.app().favourites.clone();
    let target = JoinTarget::PrivateServer {
        place: PlaceId(7),
        link_code: PrivateCode("FAKE-LINK-CODE".to_owned()),
        access_code: None,
    };
    let added = saved.iter().find(|f| f.target == target);
    assert_eq!(added.map(|f| f.name.as_str()), Some("Place 7"));
    assert!(!rig.shows("FAKE-LINK-CODE"));
    // Saved already: not offered again.
    rig.click("Favourite and recent games");
    assert!(!rig.shows("Save as favourite\u{2026}"));
}
