//! Windows of a group that are fitted to the screen.

use super::*;
use ram_core::groups::{FitScreen, GroupConfig};

const HALF: WindowRect = WindowRect {
    x: 0,
    y: 0,
    width: 960,
    height: 960,
};
const RIGHT: WindowRect = WindowRect { x: 960, ..HALF };
const FULL: WindowRect = WindowRect {
    width: 1040,
    height: 1040,
    ..HALF
};

/// Both accounts, launched from a group with a saved position that loses.
async fn fitted(rejoin: bool) -> (Rig, ProcessKey, ProcessKey) {
    let mut rig = Rig::new(true).await;
    let config = GroupConfig {
        group: "Default".to_owned(),
        default_place: Some(PlaceId(5)),
        windows: [(rig.first, CORNER)].into(),
        fit: Some(FitScreen::default()),
        relaunch: RelaunchPolicy {
            enabled: rejoin,
            ..RelaunchPolicy::default()
        },
        ..GroupConfig::default()
    };
    rig.engine.set_members("Default", &[], true).await.unwrap();
    rig.engine.save_group_config(config).await.unwrap();
    rig.engine.launch_group("Default").unwrap();
    let mut keys = Vec::new();
    for account in [rig.first, rig.second] {
        let LaunchStage::Started { process: Some(key) } = rig.outcome(account).await else {
            panic!("not started");
        };
        rig.put(key, CORNER);
        keys.push(key);
    }
    rig.engine.scan(NOW).await.unwrap();
    (rig, keys[0], keys[1])
}

impl Rig {
    pub(super) fn put(&self, process: ProcessKey, rect: WindowRect) {
        self.processes.windows.lock().unwrap().insert(process, rect);
    }

    pub(super) fn at(&self, process: ProcessKey) -> WindowRect {
        self.processes.windows.lock().unwrap()[&process]
    }
}

#[tokio::test]
async fn windows_share_the_screen_and_a_moved_one_is_left_alone() {
    let (rig, first, second) = fitted(false).await;
    assert_eq!((rig.at(first), rig.at(second)), (HALF, RIGHT));

    rig.put(first, CORNER);
    rig.engine.scan(minutes(1)).await.unwrap();
    assert_eq!(rig.at(first), CORNER);
    rig.engine.fit_again();
    rig.engine.scan(minutes(1)).await.unwrap();
    assert_eq!(rig.at(first), HALF);

    // Closed for good: the other takes the room.
    rig.engine.close_client(second).await.unwrap();
    rig.engine.scan(minutes(2)).await.unwrap();
    rig.engine.scan(minutes(2)).await.unwrap();
    assert_eq!(rig.at(first), FULL);
}

#[tokio::test]
async fn one_that_rejoins_keeps_its_place() {
    let (rig, first, second) = fitted(true).await;
    rig.kill(first);
    rig.engine.scan(minutes(1)).await.unwrap();
    assert_eq!(rig.engine.relaunches().unwrap().len(), 1);
    assert_eq!(rig.at(second), RIGHT);
}

#[tokio::test]
async fn a_minimised_window_is_not_brought_back() {
    let (rig, first, second) = fitted(false).await;
    let away = WindowRect {
        x: -32000,
        y: -32000,
        ..CORNER
    };
    rig.put(first, away);
    rig.engine.close_client(second).await.unwrap();
    rig.engine.scan(minutes(1)).await.unwrap();
    rig.engine.scan(minutes(1)).await.unwrap();
    assert_eq!(rig.at(first), away);
    // Restored by the user: fitted then.
    rig.put(first, CORNER);
    rig.engine.scan(minutes(2)).await.unwrap();
    assert_eq!(rig.at(first), FULL);
}
