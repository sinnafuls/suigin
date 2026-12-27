//! Logs that are cut short, removed, huge, locked or not UTF-8.

#![allow(clippy::unwrap_used)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use ram_core::PlaceId;
use ram_core::instance::ConnectionState;
use ram_core::traits::LogState;
use ram_watch::logs::LogTracker;
use time::OffsetDateTime;
use time::macros::datetime;

const NAME: &str = "0.700.0.7000000_20261227T115000Z_Player_AB12C_last.log";
const SINCE: OffsetDateTime = datetime!(2026-12-27 11:00 UTC);
const JOINING: &str = "[FLog::Output] ! Joining game \
    '00000000-0000-4000-8000-000000000001' place 1234 at 192.0.2.1";
const JOINED: &str = "[FLog::Network] Replicator created: 0000";

fn line(message: &str) -> String {
    format!("2026-12-27T11:50:00.000Z,1.000000,1a2b,6 {message}\n")
}

fn append(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
}

fn setup() -> (tempfile::TempDir, PathBuf, LogTracker) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(NAME);
    let tracker = LogTracker::new(folder.path().to_owned());
    (folder, path, tracker)
}

fn only(tracker: &mut LogTracker) -> LogState {
    let mut logs = tracker.poll(SINCE).unwrap();
    assert_eq!(logs.len(), 1);
    logs.remove(0).state
}

fn in_game(state: &LogState) -> bool {
    state.connection == ConnectionState::InGame && state.place == Some(PlaceId(1234))
}

#[test]
fn a_log_cut_short_is_read_again_from_the_start() {
    let (_folder, path, mut tracker) = setup();
    append(&path, (line(JOINING) + &line(JOINED)).as_bytes());
    assert!(in_game(&only(&mut tracker)));

    fs::write(&path, "").unwrap();
    assert_eq!(only(&mut tracker).connection, ConnectionState::Starting);
    append(&path, line(JOINING).as_bytes());
    assert_eq!(only(&mut tracker).connection, ConnectionState::Joining);
}

#[test]
fn a_log_that_is_rotated_away_is_dropped() {
    let (folder, path, mut tracker) = setup();
    append(&path, line(JOINING).as_bytes());
    assert_eq!(tracker.poll(SINCE).unwrap().len(), 1);

    fs::rename(&path, folder.path().join("old.log")).unwrap();
    assert!(tracker.poll(SINCE).unwrap().is_empty());
}

#[test]
fn a_line_written_in_two_parts_is_read_once_it_is_whole() {
    let (_folder, path, mut tracker) = setup();
    let joining = line(JOINING);
    let (first, rest) = joining.split_at(60);
    append(&path, first.as_bytes());
    assert_eq!(only(&mut tracker).connection, ConnectionState::Starting);
    append(&path, rest.as_bytes());
    assert_eq!(only(&mut tracker).connection, ConnectionState::Joining);
}

#[test]
fn invalid_utf8_and_a_huge_line_do_not_hide_what_follows() {
    let (_folder, path, mut tracker) = setup();
    append(&path, b"\xff\xfe\x00 not text \x80\x80\n");
    append(&path, line("[FLog::Output] \u{fffd}").as_bytes());
    append(&path, &vec![b'x'; 8 * 1024 * 1024]);
    append(&path, b"\n");
    append(&path, (line(JOINING) + &line(JOINED)).as_bytes());

    assert!(in_game(&only(&mut tracker)));
}

#[test]
fn a_locked_log_keeps_the_last_known_state() {
    let (_folder, path, mut tracker) = setup();
    append(&path, (line(JOINING) + &line(JOINED)).as_bytes());
    assert!(in_game(&only(&mut tracker)));

    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(in_game(&only(&mut tracker)));
    drop(held);
}

#[test]
fn a_folder_with_a_log_name_does_not_stop_the_others() {
    let (folder, path, mut tracker) = setup();
    fs::create_dir(folder.path().join(NAME.replace("AB12C", "FFFFF"))).unwrap();
    append(&path, (line(JOINING) + &line(JOINED)).as_bytes());

    let logs = tracker.poll(SINCE).unwrap();

    assert!(logs.iter().any(|log| in_game(&log.state)));
}
