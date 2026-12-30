//! Script hosts: what the user approved, what Suigin's scripts report back and
//! the narrow view of host processes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use uuid::Uuid;

use crate::{AccountId, UserId, WatchError};

/// A heartbeat or stats file that has not moved on for this long, while the PC
/// was awake, is stale. The script writes every few seconds; loading screens and
/// teleports pause it. A stale file is shown and never closes anything.
pub const STALE_AFTER: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKind {
    Volt,
    Seliware,
    Wave,
    Potassium,
    Custom,
}

impl HostKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Volt => "Volt",
            Self::Seliware => "Seliware",
            Self::Wave => "Wave",
            Self::Potassium => "Potassium",
            Self::Custom => "Custom folder",
        }
    }
}

/// The folders and program of one host, exactly as the user approved them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptHost {
    pub kind: HostKind,
    pub root: PathBuf,
    /// Scripts are written into these and nowhere else.
    pub autoexec: Vec<PathBuf>,
    /// Heartbeat and stats files are read from here.
    pub workspace: Option<PathBuf>,
    /// The program that may be started when the user asks.
    pub exe: Option<PathBuf>,
}

/// A script that loads code from the internet inside the client. It is on only
/// for the address the user accepted, so a changed address turns it off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteLoader {
    pub url: String,
    pub accepted_url: Option<String>,
}

impl RemoteLoader {
    pub fn active(&self) -> Option<&str> {
        let url = self.url.as_str();
        (!url.is_empty() && self.accepted_url.as_deref() == Some(url)).then_some(url)
    }
}

/// Everything off until the user approves a host and turns a script on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptSettings {
    pub hosts: Vec<ScriptHost>,
    /// Hosts whose approval is gone and whose folders may still hold Suigin's
    /// scripts. Kept until those are removed; nothing is written to them.
    pub retired: Vec<ScriptHost>,
    pub heartbeat: bool,
    pub stats: bool,
    pub tracker: RemoteLoader,
    /// Written into the tracker's script when not empty. Not a secret.
    pub tracker_id: String,
    pub game_change: RemoteLoader,
    /// Scripts the user wrote or brought in, kept in the vault, and which
    /// accounts each runs for.
    pub library: Vec<AccountScript>,
    /// Per-account scripts are written into the approved folders. Off until
    /// its own notice is accepted.
    pub per_account: bool,
    pub per_account_accepted: bool,
}

impl ScriptSettings {
    /// Notes hosts to clear of Suigin's scripts.
    pub fn retire(&mut self, hosts: impl IntoIterator<Item = ScriptHost>) {
        for host in hosts {
            if !self.retired.contains(&host) {
                self.retired.push(host);
            }
        }
    }

    /// Takes back the approval of the host at `root`.
    pub fn withdraw(&mut self, root: &Path) {
        let (gone, kept): (Vec<_>, _) = std::mem::take(&mut self.hosts)
            .into_iter()
            .partition(|h| h.root == root);
        self.hosts = kept;
        self.retire(gone);
    }

    /// Every host whose folders may hold Suigin's scripts.
    pub fn written_to(&self) -> Vec<ScriptHost> {
        self.hosts.iter().chain(&self.retired).cloned().collect()
    }

    /// For settings that come from elsewhere: nothing runs until approved here.
    pub fn leave_off(&mut self) {
        let hosts = std::mem::take(&mut self.hosts);
        self.retire(hosts);
        self.heartbeat = false;
        self.stats = false;
        self.tracker.accepted_url = None;
        self.game_change.accepted_url = None;
        self.per_account = false;
        self.per_account_accepted = false;
    }

    pub fn per_account_on(&self) -> bool {
        self.per_account && self.per_account_accepted
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Heartbeat {
    /// No file yet.
    #[default]
    NotSeen,
    /// A file is there, and has not moved on since Suigin first saw it.
    Waiting,
    Fresh,
    Stale,
    Unreadable,
}

impl Heartbeat {
    pub fn words(self) -> &'static str {
        match self {
            Self::NotSeen => "not seen",
            Self::Waiting => "waiting",
            Self::Fresh => "fresh",
            Self::Stale => "stale",
            Self::Unreadable => "unreadable",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StatsRead {
    #[default]
    NotSeen,
    Waiting,
    Fresh,
    Stale,
    /// Why, without the file's contents.
    Unreadable(String),
}

/// What the files of one running account say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountScripts {
    pub heartbeat: Heartbeat,
    pub stats: StatsRead,
    /// What its goal still misses.
    pub goal: Option<String>,
}

/// One script Suigin keeps in a host's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncedFile {
    pub path: PathBuf,
    /// Why it is not there as it should be.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptStatus {
    pub accounts: HashMap<AccountId, AccountScripts>,
    pub files: Vec<SyncedFile>,
}

/// Script host programs on this PC, known by their full path. A file name such
/// as `app.exe` alone says nothing.
pub trait HostControl: Send + Sync {
    fn running(&self, exe: &Path) -> Result<bool, WatchError>;
    fn start(&self, exe: &Path) -> Result<(), WatchError>;
    /// Ends every process of exactly this program.
    fn stop(&self, exe: &Path) -> Result<(), WatchError>;
}

/// The most a script may be, in bytes of text.
pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;
/// Scripts the library holds.
pub const MAX_SCRIPTS: usize = 200;
/// Accounts one script may be given to.
pub const MAX_SCRIPT_ACCOUNTS: usize = 10_000;
/// Characters of a script's name.
pub const MAX_SCRIPT_NAME_CHARS: usize = 60;

/// One script of the library and the accounts it runs for. It is code, not a
/// secret, and the vault keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountScript {
    pub id: Uuid,
    pub name: String,
    pub body: String,
    /// The accounts whose clients run it.
    pub accounts: Vec<AccountId>,
}

/// What is wrong with a script's name, or `None` when it can be saved.
pub fn script_name_problem(name: &str) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        Some("Give the script a name.")
    } else if name.chars().count() > MAX_SCRIPT_NAME_CHARS {
        Some("A script's name has at most 60 characters.")
    } else if name.chars().any(char::is_control) {
        Some("A script's name has no control characters.")
    } else {
        None
    }
}

/// The file name, under `suigin-account-`, that holds one script for one
/// account. The account's own ID is the stable part; its Roblox user ID is in
/// the file's guard and changes with a different sign-in.
pub fn account_file_name(account: AccountId, script: Uuid) -> String {
    format!("suigin-account-{account}-{script}.lua")
}

/// The guard at the top of every file Suigin writes for one account: it runs
/// only in the client signed in as `user`. Every other client that loads it
/// does nothing.
pub fn account_guard(user: UserId) -> String {
    format!(
        "-- Written by Suigin for one account. Runs only in that account's client.\n\
         local ok, players = pcall(function() return game:GetService(\"Players\") end)\n\
         local me = ok and players and players.LocalPlayer\n\
         if not me or tostring(me.UserId) ~= \"{}\" then return end\n",
        user.0
    )
}

/// The file Suigin writes for one account and one script: the guard, the
/// script's name as a comment on one line, then the script itself.
pub fn account_script_text(user: UserId, name: &str, body: &str) -> String {
    let body = body.strip_prefix('\u{feff}').unwrap_or(body);
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!(
        "{}{}\n{body}",
        account_guard(user),
        format_args!("-- {name}")
    )
}

/// The Roblox user a file Suigin wrote runs for, read back from its guard.
pub fn guarded_user(text: &str) -> Option<UserId> {
    let at = text.find("~= \"")? + 4;
    let rest = &text[at..];
    let end = rest.find('"')?;
    rest[..end].parse().ok().map(UserId)
}
