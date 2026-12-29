//! Follows the Player logs of running clients.
//!
//! Lines hold user IDs and IP addresses. Only typed values leave this module:
//! numbers, the job UUID, timestamps and reasons from a fixed table.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use ram_core::account::{BrowserTrackerId, JobId, PlaceId, UniverseId};
use ram_core::instance::{ConnectionState, ProcessKey};
use ram_core::traits::LogState;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Duration, OffsetDateTime, PrimitiveDateTime};
use uuid::Uuid;

use crate::patterns::{self, Kind};

/// Longer lines are skipped. The ones we read are a few hundred bytes.
const MAX_LINE: usize = 16 * 1024;
const CHUNK: usize = 64 * 1024;
/// The code of a disconnect the user asked for.
pub const CLIENT_LEFT: u32 = 285;

/// A disconnect code in plain English, as RoALT reads them.
pub fn disconnect_reason(code: u32) -> String {
    let text = match code {
        17 | 279 => "Could not connect to the game",
        260..=262 | 266 | 277 => "The connection to the server was lost",
        264 | 273 => "The account signed in somewhere else",
        267 => "Kicked by the game",
        268 => "Kicked for unexpected client behaviour",
        271 | 274 | 288 => "The server shut down",
        275 => "Roblox is down for maintenance",
        278 => "Disconnected for being idle",
        280 => "The Roblox client is out of date",
        CLIENT_LEFT => "You left the game",
        524 => "Not allowed to join this game",
        529 => "Roblox had a service problem",
        600 => "Banned from this experience",
        610 => "Could not join the game",
        769..=773 => "The teleport failed",
        _ => return format!("Disconnected (code {code})"),
    };
    text.to_owned()
}

/// What an ended process's log means: without the client's shutdown line the
/// exit is taken to be a crash.
pub fn exit_state(log: Option<&LogState>) -> ConnectionState {
    match log.map(|l| &l.connection) {
        Some(state @ ConnectionState::Exited { .. }) => state.clone(),
        _ => ConnectionState::Exited { crashed: true },
    }
}

/// Turns the bytes of one log into its state, however they are split.
struct Parser {
    state: LogState,
    since: Option<OffsetDateTime>,
    /// The disconnect was not the user's doing, so leaving for the home screen
    /// afterwards does not hide it.
    involuntary: bool,
    partial: Vec<u8>,
    skipping: bool,
}

impl Default for Parser {
    fn default() -> Self {
        Self {
            state: LogState {
                tracker: None,
                connection: ConnectionState::Starting,
                place: None,
                universe: None,
                job: None,
                joined_at: None,
                joined: false,
                sign_in_failed: false,
                sign_in_status: None,
            },
            since: None,
            involuntary: false,
            partial: Vec::new(),
            skipping: false,
        }
    }
}

impl Parser {
    fn feed(&mut self, mut bytes: &[u8]) {
        while let Some(end) = bytes.iter().position(|&b| b == b'\n') {
            self.buffer(&bytes[..end]);
            if !self.skipping {
                let line = std::mem::take(&mut self.partial);
                self.line(String::from_utf8_lossy(&line).trim_end());
            }
            self.partial.clear();
            self.skipping = false;
            bytes = &bytes[end + 1..];
        }
        self.buffer(bytes);
    }

    fn buffer(&mut self, bytes: &[u8]) {
        if self.skipping || self.partial.len() + bytes.len() > MAX_LINE {
            self.skipping = true;
            self.partial.clear();
        } else {
            self.partial.extend_from_slice(bytes);
        }
    }

    fn line(&mut self, line: &str) {
        let Some(found) = patterns::match_line(line) else {
            return;
        };
        // Only a new join overrides a shutdown line.
        if matches!(self.state.connection, ConnectionState::Exited { .. })
            && found.kind != Kind::Joining
        {
            return;
        }
        let at = OffsetDateTime::parse(found.timestamp, &Rfc3339).ok();
        let first_number = found.first.and_then(|n| n.parse::<u64>().ok());
        match found.kind {
            Kind::Tracker => {
                if let Some(id) = first_number {
                    self.state.tracker = Some(BrowserTrackerId(id));
                }
            }
            Kind::Universe => self.state.universe = first_number.map(UniverseId),
            // Also a teleport, when it is not the first.
            Kind::Joining => {
                let job = found.first.and_then(|j| Uuid::parse_str(j).ok());
                self.state.job = job.map(JobId);
                self.state.place = found.second.and_then(|p| p.parse().ok()).map(PlaceId);
                self.state.universe = None;
                self.state.joined_at = None;
                self.involuntary = false;
                self.set(ConnectionState::Joining, at);
            }
            Kind::Joined => {
                if self.state.connection == ConnectionState::Joining {
                    self.state.joined_at = at;
                    self.state.joined = true;
                    self.set(ConnectionState::InGame, at);
                }
            }
            Kind::Disconnected => {
                let Some(code) = first_number.and_then(|c| u32::try_from(c).ok()) else {
                    return;
                };
                let voluntary = code == CLIENT_LEFT;
                if voluntary && (self.involuntary || self.state.connection == ConnectionState::Home)
                {
                    return;
                }
                self.involuntary = !voluntary;
                let reason = disconnect_reason(code);
                let code = Some(code);
                self.set(ConnectionState::Disconnected { code, reason }, at);
            }
            Kind::LostConnection => {
                self.involuntary = true;
                if !matches!(
                    self.state.connection,
                    ConnectionState::Disconnected { code: Some(_), .. }
                ) {
                    self.lost("The connection to the server was lost", at);
                }
            }
            Kind::ReplicationEnded => {
                if matches!(
                    self.state.connection,
                    ConnectionState::Joining | ConnectionState::InGame
                ) {
                    self.lost("Disconnected from the server", at);
                }
            }
            Kind::LeftGame => {
                if !self.involuntary {
                    self.set(ConnectionState::Home, at);
                }
            }
            // After a join these lines would be about something else.
            Kind::SignInError => {
                if !self.state.joined {
                    self.state.sign_in_status = first_number.and_then(|c| u16::try_from(c).ok());
                }
            }
            Kind::SignInFailed => {
                if !self.state.joined {
                    self.state.sign_in_failed = true;
                    self.involuntary = true;
                    let reason = match self.state.sign_in_status {
                        Some(429) => "Roblox refused the sign-in: too many in a short time",
                        _ => "Roblox did not accept the sign-in",
                    };
                    self.lost(reason, at);
                }
            }
            // The same line ends a client the user closed and one that gave up
            // on signing in. Nobody asked for the second.
            Kind::Closing => {
                let crashed = self.state.sign_in_failed && !self.state.joined;
                self.set(ConnectionState::Exited { crashed }, at);
            }
            Kind::Ignored => {}
        }
    }

    fn lost(&mut self, reason: &str, at: Option<OffsetDateTime>) {
        let reason = reason.to_owned();
        self.set(ConnectionState::Disconnected { code: None, reason }, at);
    }

    /// `since` marks the start of a kind of state, so a second line about the
    /// same disconnect does not restart its timer.
    fn set(&mut self, next: ConnectionState, at: Option<OffsetDateTime>) {
        if std::mem::discriminant(&self.state.connection) != std::mem::discriminant(&next) {
            self.since = at;
        }
        self.state.connection = next;
    }
}

/// One followed log.
#[derive(Clone, Debug, PartialEq)]
pub struct LogSnapshot {
    pub path: PathBuf,
    /// From the file name.
    pub started: OffsetDateTime,
    pub state: LogState,
    /// When `state.connection` last changed kind, by the log's own clock.
    pub since: Option<OffsetDateTime>,
}

struct Followed {
    started: OffsetDateTime,
    offset: u64,
    parser: Parser,
}

/// Follows the Player logs in a folder.
pub struct LogTracker {
    folder: PathBuf,
    logs: HashMap<PathBuf, Followed>,
}

/// `%LOCALAPPDATA%\Roblox\logs`.
pub fn default_folder() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(local).join("Roblox").join("logs"))
}

fn name_time(name: &str) -> Option<OffsetDateTime> {
    let format = format_description!("[year][month][day]T[hour][minute][second]Z");
    let time = PrimitiveDateTime::parse(patterns::player_log_time(name)?, format).ok()?;
    Some(time.assume_utc())
}

/// Reads what was appended since the last call.
fn tail(path: &Path, followed: &mut Followed) -> io::Result<()> {
    // std opens with read, write and delete sharing, so Roblox is not blocked.
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    // shortcut: a file rewritten to at least its old length is not noticed;
    // upgrade when Roblox is seen reusing log files.
    if length < followed.offset {
        followed.offset = 0;
        followed.parser = Parser::default();
    }
    file.seek(SeekFrom::Start(followed.offset))?;
    let mut rest = file.take(length - followed.offset);
    let mut chunk = vec![0; CHUNK];
    loop {
        let read = rest.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        followed.parser.feed(&chunk[..read]);
        followed.offset += read as u64;
    }
}

impl LogTracker {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            logs: HashMap::new(),
        }
    }

    /// Reads new lines of every log started at or after `since` (less a minute
    /// of slack), oldest first. Pass the start of the oldest running client:
    /// older logs are neither opened nor kept. A file that cannot be read now
    /// keeps its last state and is tried again; a missing folder has no logs.
    pub fn poll(&mut self, since: OffsetDateTime) -> io::Result<Vec<LogSnapshot>> {
        let cutoff = since.saturating_sub(Duration::minutes(1));
        let entries = match fs::read_dir(&self.folder) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let mut present = HashSet::new();
        for entry in entries.into_iter().flatten() {
            let entry = entry?;
            let Some(started) = entry.file_name().to_str().and_then(name_time) else {
                continue;
            };
            if started < cutoff {
                continue;
            }
            let path = entry.path();
            present.insert(path.clone());
            self.logs.entry(path).or_insert_with(|| Followed {
                started,
                offset: 0,
                parser: Parser::default(),
            });
        }
        self.logs.retain(|path, _| present.contains(path));
        let mut snapshots = Vec::new();
        for (path, followed) in &mut self.logs {
            // Locked or just removed: the next poll sorts it out.
            let _ = tail(path, followed);
            snapshots.push(LogSnapshot {
                path: path.clone(),
                started: followed.started,
                state: followed.parser.state.clone(),
                since: followed.parser.since,
            });
        }
        snapshots.sort_by(|a, b| (a.started, &a.path).cmp(&(b.started, &b.path)));
        Ok(snapshots)
    }
}

/// Pairs clients with their logs; values index into `logs`. `processes` carry
/// the tracker ID when the caller knows which one it started them with. Those
/// are matched by ID first, the rest by the closest start time.
pub fn match_logs(
    processes: &[(ProcessKey, Option<BrowserTrackerId>)],
    logs: &[LogSnapshot],
) -> HashMap<ProcessKey, usize> {
    // Log names have whole seconds, hence the little slack before the start.
    let early = Duration::seconds(2);
    let late = Duration::minutes(2);
    let mut pairs = Vec::new();
    for &(process, tracker) in processes {
        let created = crate::process_started_at(process);
        for (index, log) in logs.iter().enumerate() {
            let delay = log.started - created;
            let same_tracker = match (tracker, log.state.tracker) {
                (Some(a), Some(b)) if a != b => continue,
                (Some(_), Some(_)) => true,
                _ => false,
            };
            // A tracker ID is proof enough however late the log is.
            if delay >= -early && (same_tracker || delay <= late) {
                pairs.push((!same_tracker, delay.abs(), process, index));
            }
        }
    }
    pairs.sort_by_key(|&(by_time, delay, process, index)| (by_time, delay, process.pid, index));
    let mut matched = HashMap::new();
    let mut used = HashSet::new();
    for (_, _, process, index) in pairs {
        if !matched.contains_key(&process) && used.insert(index) {
            matched.insert(process, index);
        }
    }
    matched
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;

    use proptest::prelude::*;
    use time::macros::datetime;

    use super::*;
    use crate::testing::key;

    const JOB_A: &str = "00000000-0000-4000-8000-00000000000a";
    const JOB_B: &str = "00000000-0000-4000-8000-00000000000b";
    const NAME: &str = "0.730.0.7300123_20261227T100000Z_Player_1A2B3_last.log";

    fn line(second: u8, message: &str) -> String {
        format!("2026-12-27T10:00:{second:02}.000Z,{second}.0,1f2c,6 {message}\r\n")
    }

    fn joining(second: u8, job: &str, place: u64) -> String {
        line(
            second,
            &format!("[FLog::Output] ! Joining game '{job}' place {place} at 192.0.2.7"),
        )
    }

    /// Joined, teleported, then disconnected by the server.
    fn session() -> String {
        [
            line(1, "[FLog::LogWin32BTId] websiteBTId is 4321"),
            "noise without a prefix\n".to_owned(),
            joining(2, JOB_A, 1234),
            line(3, "[FLog::Network] Replicator created: 00000000"),
            line(4, "[FLog::GameJoinLoadTime] Report game_join_loadtime: placeid:1234, join_time:0.5, universeid:5678, userid:9999"),
            line(5, "[FLog::Network] Time to disconnect replication data: 0.1"),
            joining(6, JOB_B, 1235),
            line(7, "[FLog::Network] Replicator created: 00000000"),
            line(8, "[FLog::Network] Lost connection with reason : SECRET-TEXT 192.0.2.9"),
            line(9, "Connection closed by server for reason: RCC: 288 (DisconnectServerShutdown)"),
            line(10, "[FLog::SingleSurfaceApp] leaveUGCGameInternal"),
        ]
        .concat()
    }

    fn exit() -> String {
        line(11, "[FLog::SingleSurfaceApp] shutDown: (stage:UGCGame).")
    }

    fn parse(bytes: &[u8]) -> Parser {
        let mut parser = Parser::default();
        parser.feed(bytes);
        parser
    }

    fn outcome(parser: &Parser) -> (LogState, Option<OffsetDateTime>) {
        (parser.state.clone(), parser.since)
    }

    #[test]
    fn a_whole_session() {
        let text = session();
        let upto = |needle: &str| {
            let end = text.find(needle).unwrap();
            let end = end + text[end..].find('\n').unwrap() + 1;
            parse(&text.as_bytes()[..end])
        };
        let joined = upto("universeid");
        assert_eq!(joined.state.connection, ConnectionState::InGame);
        assert_eq!(joined.state.tracker, Some(BrowserTrackerId(4321)));
        assert_eq!(joined.state.place, Some(PlaceId(1234)));
        assert_eq!(joined.state.universe, Some(UniverseId(5678)));
        assert_eq!(joined.state.job.unwrap().to_string(), JOB_A);
        let at = datetime!(2026-12-27 10:00:03 UTC);
        assert_eq!(joined.state.joined_at, Some(at));

        let teleported = upto("10:00:07");
        assert_eq!(teleported.state.connection, ConnectionState::InGame);
        assert_eq!(teleported.state.place, Some(PlaceId(1235)));
        assert_eq!(teleported.state.job.unwrap().to_string(), JOB_B);
        assert_eq!(teleported.state.universe, None);

        // Leaving for home after a shutdown keeps the reason.
        let dropped = parse(text.as_bytes());
        assert_eq!(
            dropped.state.connection,
            ConnectionState::Disconnected {
                code: Some(288),
                reason: "The server shut down".to_owned()
            }
        );
        assert_eq!(dropped.since, Some(datetime!(2026-12-27 10:00:08 UTC)));

        let closed = parse((text + &exit()).as_bytes()).state;
        let clean = ConnectionState::Exited { crashed: false };
        assert_eq!(closed.connection, clean);
        assert_eq!(exit_state(Some(&closed)), clean);
        assert_eq!(
            exit_state(Some(&joined.state)),
            ConnectionState::Exited { crashed: true }
        );
    }

    #[test]
    fn a_refused_sign_in_is_not_an_exit_the_user_asked_for() {
        let refused = line(1, "[FLog::Warning] WebLogin HTTP error, statusCode: 429")
            + &line(
                2,
                "[FLog::Warning] WebLogin authentication is failed and App is quitting",
            );
        let quitting = parse(refused.as_bytes()).state;
        assert!(quitting.sign_in_failed);
        assert_eq!(quitting.sign_in_status, Some(429));
        assert!(matches!(
            quitting.connection,
            ConnectionState::Disconnected { code: None, .. }
        ));
        let closed = line(3, "[FLog::SingleSurfaceApp] shutDown: (stage:None).");
        let gone = parse((refused + &closed).as_bytes()).state;
        assert_eq!(
            exit_state(Some(&gone)),
            ConnectionState::Exited { crashed: true }
        );
        // An error that a retry got past changes nothing.
        let passed = line(1, "[FLog::Warning] WebLogin HTTP error, statusCode: 429")
            + &joining(2, JOB_A, 1)
            + &closed;
        let state = parse(passed.as_bytes()).state;
        assert_eq!(state.connection, ConnectionState::Exited { crashed: false });
    }

    #[test]
    fn leaving_on_purpose_is_home() {
        let left = "Disconnected from server for reason: Player: 285 (DisconnectClientInitiated)";
        let leave = "[FLog::SingleSurfaceApp] leaveUGCGameInternal";
        for order in [[left, leave], [leave, left]] {
            let text = joining(1, JOB_A, 1) + &line(2, order[0]) + &line(3, order[1]);
            let state = parse(text.as_bytes()).state;
            assert_eq!(state.connection, ConnectionState::Home, "{order:?}");
        }
    }

    #[test]
    fn raw_line_content_never_reaches_debug_output() {
        let private = [
            line(1, "[FLog::Output] SECRET-TEXT userid:9999 192.0.2.44"),
            line(
                2,
                "[FLog::Network] Lost connection with reason : SECRET-TEXT 192.0.2.44",
            ),
            line(
                3,
                "Disconnected from server for reason: SECRET-TEXT: 4000 (SECRET-TEXT 9999)",
            ),
        ];
        let text = session() + &private.concat();
        for end in (0..=text.len()).step_by(37).chain([text.len()]) {
            let debug = format!("{:?}", parse(&text.as_bytes()[..end]).state);
            for secret in ["SECRET", "9999", "192.0.2", "Replicator"] {
                assert!(!debug.contains(secret), "{secret} in {debug}");
            }
        }
        let debug = format!("{:?}", parse(text.as_bytes()).state);
        assert!(debug.contains("code 4000"), "{debug}");
    }

    #[test]
    fn long_lines_are_skipped_in_bounded_memory() {
        let mut parser = Parser::default();
        for _ in 0..1000 {
            parser.feed(&[b'x'; 4096]);
            assert!(parser.partial.capacity() <= 2 * MAX_LINE);
        }
        parser.feed(b"\n");
        parser.feed(joining(1, JOB_A, 1).as_bytes());
        assert_eq!(parser.state.connection, ConnectionState::Joining);
    }

    proptest! {
        #[test]
        fn chunking_does_not_matter(cuts in prop::collection::vec(1usize..90, 1..60)) {
            let text = session() + &exit();
            let mut parser = Parser::default();
            let mut rest = text.as_bytes();
            let mut sizes = cuts.iter().cycle();
            while !rest.is_empty() {
                let size = sizes.next().copied().unwrap_or(1).min(rest.len());
                parser.feed(&rest[..size]);
                rest = &rest[size..];
            }
            prop_assert_eq!(outcome(&parser), outcome(&parse(text.as_bytes())));
        }

        #[test]
        fn arbitrary_bytes_never_break_the_parser(
            chunks in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..600), 0..20),
            head in 0usize..400,
        ) {
            let mut parser = Parser::default();
            let text = session();
            for chunk in chunks {
                // Real line starts before the noise reach deeper code.
                parser.feed(&text.as_bytes()[..head.min(text.len())]);
                parser.feed(&chunk);
                prop_assert!(parser.partial.len() <= MAX_LINE);
            }
        }
    }

    fn append(path: &Path, text: &[u8]) {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text).unwrap();
    }

    #[test]
    fn tracker_follows_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        let since = datetime!(2026-12-27 10:00 UTC);
        let path = folder.path().join(NAME);
        let text = joining(1, JOB_A, 1234);
        let (head, tail) = text.split_at(60);
        append(&path, head.as_bytes());
        for other in [
            "0.730.0.1_20261227T100000Z_Player_1A_CrashHandler_last.log",
            "0.730.0.1_20261226T100000Z_Player_1A_last.log",
        ] {
            append(&folder.path().join(other), text.as_bytes());
        }
        let mut tracker = LogTracker::new(folder.path().to_owned());

        let found = tracker.poll(since).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].state.connection, ConnectionState::Starting);

        append(&path, tail.as_bytes());
        append(&path, b"\xff\xfe broken \xc3\n");
        let found = tracker.poll(since).unwrap();
        assert_eq!(found[0].state.connection, ConnectionState::Joining);

        // Locked by someone else: the last state stays.
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let found = tracker.poll(since).unwrap();
        assert_eq!(found[0].state.connection, ConnectionState::Joining);
        drop(lock);

        // Truncated: read again from the start.
        fs::write(&path, line(2, "[FLog::LogWin32BTId] websiteBTId is 7")).unwrap();
        let state = tracker.poll(since).unwrap()[0].state.clone();
        assert_eq!(state.connection, ConnectionState::Starting);
        assert_eq!(state.tracker, Some(BrowserTrackerId(7)));

        // A second launch gets its own log.
        let second = folder.path().join(NAME.replace("100000Z", "100500Z"));
        append(&second, text.as_bytes());
        assert_eq!(tracker.poll(since).unwrap().len(), 2);
        fs::remove_file(&path).unwrap();
        assert_eq!(tracker.poll(since).unwrap().len(), 1);

        let mut missing = LogTracker::new(folder.path().join("missing"));
        assert!(missing.poll(since).unwrap().is_empty());
    }

    #[test]
    fn logs_match_by_tracker_then_start_time() {
        let base = datetime!(2026-12-27 10:00 UTC);
        let log = |seconds: i64, tracker: Option<u64>| {
            let mut state = Parser::default().state;
            state.tracker = tracker.map(BrowserTrackerId);
            LogSnapshot {
                path: PathBuf::new(),
                started: base + Duration::seconds(seconds),
                state,
                since: None,
            }
        };
        let logs = [
            log(1, Some(2)),
            log(2, Some(1)),
            log(31, None),
            log(-60, None),
        ];
        let first = key(1, base);
        let second = key(2, base);
        let third = key(3, base + Duration::seconds(30));
        let stranger = key(4, base + Duration::hours(1));
        let matched = match_logs(
            &[
                (first, Some(BrowserTrackerId(1))),
                (second, Some(BrowserTrackerId(2))),
                (third, None),
                (stranger, None),
            ],
            &logs,
        );
        assert_eq!(
            matched,
            HashMap::from([(first, 1), (second, 0), (third, 2)])
        );
    }
}
