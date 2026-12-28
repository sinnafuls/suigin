use ram_core::instance::ProcessKey;
use time::macros::datetime;

use super::*;

fn seen() -> Seen {
    Seen::new(ProcessKey { pid: 1, started: 1 })
}

#[test]
fn a_heartbeat_is_fresh_only_while_the_server_time_moves() {
    let at = |second| Some(datetime!(2026-12-27 12:00 UTC) + time::Duration::seconds(second));
    let mut seen = seen();
    // The server time in the file, the awake clock and what is said.
    let steps = [
        (None, 0, Heartbeat::NotSeen),
        (at(0), 1, Heartbeat::Waiting),
        (at(3), 4, Heartbeat::Fresh),
        // Unchanged, or older: no progress, whatever the PC's clock says.
        (at(3), 100, Heartbeat::Fresh),
        (at(-9000), 125, Heartbeat::Stale),
        (None, 200, Heartbeat::Stale),
        (at(6), 201, Heartbeat::Fresh),
    ];
    for (time, awake, expected) in steps {
        let said = seen.heartbeat(time, false, Duration::from_secs(awake));
        assert_eq!(said, expected, "at {awake}");
    }
    // A file from long ago, first seen now, is not fresh.
    let mut old = self::seen();
    for (awake, expected) in [(0, Heartbeat::Waiting), (121, Heartbeat::Stale)] {
        assert_eq!(
            old.heartbeat(at(0), false, Duration::from_secs(awake)),
            expected
        );
    }
}

#[test]
fn a_heartbeat_of_another_player_or_half_written_says_nothing() {
    let cases = [
        (
            r#"{"playerName":"Fake","time":"2026-12-27T12:00:00Z"}"#,
            true,
        ),
        (
            r#"{"playerName":"stranger","time":"2026-12-27T12:00:00Z"}"#,
            false,
        ),
        (r#"{"playerName":"fake","time":"yesterday"}"#, false),
        (r#"{"playerName":"fake","ti"#, false),
        ("[]", false),
    ];
    for (file, said) in cases {
        assert_eq!(beat_time(file.as_bytes(), "fake").is_some(), said, "{file}");
    }
}

#[test]
fn stats_count_only_after_a_write_was_seen() {
    let file = |level: u32, written: u64| {
        let text = format!(r#"{{"game":"g","values":{{"level":{level}}},"flags":{{}}}}"#);
        let written = SystemTime::UNIX_EPOCH + Duration::from_secs(written);
        Some(Ok((written, text.into_bytes())))
    };
    let mut seen = seen();
    let steps = [
        (file(1, 5), 0, StatsRead::Waiting),
        (file(1, 5), 10, StatsRead::Waiting),
        (file(2, 5), 20, StatsRead::Fresh),
        (file(2, 5), 141, StatsRead::Stale),
        // A write time that goes back is still a write.
        (file(2, 1), 150, StatsRead::Fresh),
    ];
    for (found, awake, expected) in steps {
        let (said, stats) = seen.stats(found, Duration::from_secs(awake));
        assert_eq!(said, expected, "at {awake}");
        assert_eq!(stats.is_some(), said == StatsRead::Fresh);
    }
    let half = Some(Ok((SystemTime::UNIX_EPOCH, b"{\"game\":".to_vec())));
    let (said, stats) = seen.stats(half, Duration::from_secs(160));
    assert!(matches!(said, StatsRead::Unreadable(_)) && stats.is_none());
}
