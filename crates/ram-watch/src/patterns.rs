//! Every Roblox log pattern. A Roblox change should only touch this file.
//!
//! Sources and status follow docs/platform.md section 4: `[L]` is its sample of
//! 2026 client lines (confirmed), `[C]` the original C# (unconfirmed on current
//! clients, not present in `[L]`).

use std::sync::LazyLock;

use regex::Regex;

/// `<UTC>,<seconds>,<thread>,<digit>[,<Severity>] [<channel>] message`.
/// `[L]`, confirmed; `[C]` lacked the severity field.
const LINE: &str = r"^(\S+Z),[\d.]+,[0-9a-fA-F]+,\d+(?:,\w+)?\s+(?:\[([^\]]*)\]\s*)?(.*)$";

/// `<version>_<UTC>_Player_<HEX>_last.log`; crash handler logs end
/// `_CrashHandler_last.log` and do not match. `[L]`, confirmed.
const FILE_NAME: &str = r"^[\d.]+_(\d{8}T\d{6}Z)_Player_[0-9A-Fa-f]+_last\.log$";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Tracker,
    /// Captures job and place.
    Joining,
    Universe,
    Joined,
    /// Captures the code.
    Disconnected,
    /// Replication ended; says nothing about why.
    ReplicationEnded,
    LostConnection,
    /// Captures the HTTP status of a failed sign-in request.
    SignInError,
    /// The client could not sign in and quits by itself.
    SignInFailed,
    LeftGame,
    Closing,
    /// Recognised, changes nothing on its own.
    Ignored,
}

#[derive(Clone, Copy)]
enum Channel {
    Is(&'static str),
    /// The channel was not recorded in the sample. Anything except game script
    /// output, which could otherwise forge the line.
    NotOutput,
}

impl Channel {
    fn accepts(self, found: &str) -> bool {
        match self {
            Self::Is(wanted) => found == wanted,
            Self::NotOutput => found != "FLog::Output",
        }
    }
}

const NETWORK: Channel = Channel::Is("FLog::Network");
const APP: Channel = Channel::Is("FLog::SingleSurfaceApp");
const CONTROLLER: Channel = Channel::Is("FLog::UGCGameController");
const SURFACE: Channel = Channel::Is("FLog::SurfaceController");

const MESSAGES: &[(Channel, &str, Kind)] = &[
    // [L] confirmed
    (
        Channel::Is("FLog::LogWin32BTId"),
        r"websiteBTId is (\d+)",
        Kind::Tracker,
    ),
    // [L] confirmed, and [C]
    (
        Channel::Is("FLog::Output"),
        r"^! Joining game '([0-9a-fA-F-]{36})' place (\d+) at [\d.]+",
        Kind::Joining,
    ),
    // [L] confirmed. The line also holds a user ID.
    (
        Channel::Is("FLog::GameJoinLoadTime"),
        r"^Report game_join_loadtime:.*?\buniverseid:(\d+)",
        Kind::Universe,
    ),
    // [L] confirmed line; reading it as "joined" is an assumption
    (NETWORK, r"^Replicator created:", Kind::Joined),
    // [L] confirmed
    (
        NETWORK,
        r"^Time to disconnect replication data:",
        Kind::ReplicationEnded,
    ),
    // [L] confirmed
    (
        Channel::NotOutput,
        r"^Disconnected from server for reason: [^:]*:\s*(\d+)",
        Kind::Disconnected,
    ),
    // [L] confirmed
    (
        Channel::NotOutput,
        r"^Connection closed by server for reason: [^:]*:\s*(\d+)",
        Kind::Disconnected,
    ),
    // [L] confirmed
    (
        NETWORK,
        r"^Disconnection Notification\. Reason: (\d+)",
        Kind::Disconnected,
    ),
    // [L] confirmed. The text after it is free-form and is never kept.
    (
        NETWORK,
        r"^Lost connection with reason :",
        Kind::LostConnection,
    ),
    // Read in logs of client 0.751 (December 2026), confirmed. The client quits
    // with an ordinary shutdown line afterwards.
    (
        Channel::Is("FLog::Warning"),
        r"^WebLogin HTTP error, statusCode: (\d+)",
        Kind::SignInError,
    ),
    (
        Channel::Is("FLog::Warning"),
        r"^WebLogin authentication is failed",
        Kind::SignInFailed,
    ),
    // [L] confirmed
    (APP, r"^leaveUGCGameInternal", Kind::LeftGame),
    // [L] confirmed
    (APP, r"^shutDown:", Kind::Closing),
    // [C] unconfirmed
    (
        NETWORK,
        r"^Sending disconnect with reason: (\d+)",
        Kind::Disconnected,
    ),
    // [C] unconfirmed, both forms
    (
        APP,
        r"^returnToLuaApp: \.\.\. App (?:not yet|has been) initialized, returning from game\.",
        Kind::LeftGame,
    ),
    // [C] unconfirmed
    (
        CONTROLLER,
        r"^UGCGameController, initialized DataModel\(\w+\)",
        Kind::Joined,
    ),
    // [C] unconfirmed
    (
        SURFACE,
        r"^SurfaceController\[_:1\]::start dataModel\(\w+\)",
        Kind::Joined,
    ),
    // [C] unconfirmed
    (
        CONTROLLER,
        r"^UGCGameController::leave \(blocking:\d+\) dataModel\(\w+\)",
        Kind::LeftGame,
    ),
    // [C] unconfirmed; the original used these two only to double-check a
    // return to the home screen
    (SURFACE, r"^SurfaceController\[_:1\]::stop", Kind::Ignored),
    (
        SURFACE,
        r"^SurfaceController\[_:1\]::pause dataModel\(\w+\), view\(\w+\), destroyView:\d+\.",
        Kind::Ignored,
    ),
];

static LINE_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(LINE).ok());
static FILE_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(FILE_NAME).ok());
// A pattern that fails to compile is dropped here and caught by a test.
static COMPILED: LazyLock<Vec<(Channel, Regex, Kind)>> = LazyLock::new(|| {
    MESSAGES
        .iter()
        .filter_map(|&(channel, source, kind)| Some((channel, Regex::new(source).ok()?, kind)))
        .collect()
});

pub struct Match<'a> {
    pub kind: Kind,
    pub timestamp: &'a str,
    /// The pattern's capture groups.
    pub first: Option<&'a str>,
    pub second: Option<&'a str>,
}

pub fn match_line(line: &str) -> Option<Match<'_>> {
    let parts = LINE_REGEX.as_ref()?.captures(line)?;
    let timestamp = parts.get(1)?.as_str();
    let channel = parts.get(2).map_or("", |m| m.as_str());
    let message = parts.get(3)?.as_str();
    COMPILED
        .iter()
        .filter(|(wanted, ..)| wanted.accepts(channel))
        .find_map(|(_, regex, kind)| {
            let found = regex.captures(message)?;
            Some(Match {
                kind: *kind,
                timestamp,
                first: found.get(1).map(|m| m.as_str()),
                second: found.get(2).map(|m| m.as_str()),
            })
        })
}

/// The start time field of a Player log's file name.
pub fn player_log_time(name: &str) -> Option<&str> {
    let found = FILE_REGEX.as_ref()?.captures(name)?;
    found.get(1).map(|m| m.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_compiles_and_matches_its_line() {
        assert!(LINE_REGEX.is_some() && FILE_REGEX.is_some());
        assert_eq!(COMPILED.len(), MESSAGES.len());
        let game = "00000000-0000-4000-8000-000000000000";
        let joining = format!("[FLog::Output] ! Joining game '{game}' place 1234 at 192.0.2.1");
        // One invented line per entry of MESSAGES, in order.
        let lines = [
            "[FLog::LogWin32BTId] LogWin32BTId: websiteBTId is 1234",
            joining.as_str(),
            "[FLog::GameJoinLoadTime] Report game_join_loadtime: placeid:1234, join_time:0.5, universeid:5678, userid:1234",
            "[FLog::Network] Replicator created: 0000000000000000",
            "[FLog::Network] Time to disconnect replication data: 0.1",
            "Disconnected from server for reason: Player: 285 (DisconnectClientInitiated)",
            "Connection closed by server for reason: RCC: 288 (DisconnectServerShutdown)",
            "[FLog::Network] Disconnection Notification. Reason: 267",
            "[FLog::Network] Lost connection with reason : invented text",
            "[FLog::Warning] WebLogin HTTP error, statusCode: 429",
            "[FLog::Warning] WebLogin authentication is failed and App is quitting",
            "[FLog::SingleSurfaceApp] leaveUGCGameInternal",
            "[FLog::SingleSurfaceApp] shutDown: (stage:UGCGame).",
            "[FLog::Network] Sending disconnect with reason: 277",
            "[FLog::SingleSurfaceApp] returnToLuaApp: ... App not yet initialized, returning from game.",
            "[FLog::UGCGameController] UGCGameController, initialized DataModel(1a2b)",
            "[FLog::SurfaceController] SurfaceController[_:1]::start dataModel(1a2b)",
            "[FLog::UGCGameController] UGCGameController::leave (blocking:1) dataModel(1a2b)",
            "[FLog::SurfaceController] SurfaceController[_:1]::stop",
            "[FLog::SurfaceController] SurfaceController[_:1]::pause dataModel(1a2b), view(3c4d), destroyView:1.",
        ];
        assert_eq!(lines.len(), MESSAGES.len());
        for (message, &(_, _, kind)) in lines.iter().zip(MESSAGES) {
            for severity in ["", ",Info"] {
                let line = format!("2026-12-27T10:00:00.000Z,1.5,1f2c,6{severity} {message}");
                let found = match_line(&line).map(|m| m.kind);
                assert_eq!(found, Some(kind), "{line}");
            }
        }
        let returned = "2026-12-27T10:00:00.000Z,1.5,1f2c,6 [FLog::SingleSurfaceApp] returnToLuaApp: ... App has been initialized, returning from game.";
        assert_eq!(match_line(returned).map(|m| m.kind), Some(Kind::LeftGame));
    }

    #[test]
    fn script_output_cannot_forge_a_disconnect() {
        let line = "2026-12-27T10:00:00.000Z,1.5,1f2c,6 [FLog::Output] Disconnected from server for reason: Player: 267";
        assert!(match_line(line).is_none());
    }

    #[test]
    fn only_player_logs() {
        assert_eq!(
            player_log_time("0.730.0.7300123_20261227T100000Z_Player_1A2B3_last.log"),
            Some("20261227T100000Z")
        );
        assert_eq!(
            player_log_time("0.730.0.7300123_20261227T100000Z_Player_1A2B3_CrashHandler_last.log"),
            None
        );
        assert_eq!(player_log_time("notes.txt"), None);
    }
}
