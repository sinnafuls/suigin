//! Script hosts, what their scripts report and goals. A child of `clients`,
//! which holds the watcher and the timed switch.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use ram_core::goals::{Goal as ScriptGoal, GoalProfile, Stats};
use ram_core::instance::ProcessKey;
use ram_core::schedule::ListOwner;
use ram_core::scripts::{
    AccountScript, AccountScripts, Heartbeat, HostControl, HostKind, MAX_SCRIPT_ACCOUNTS,
    MAX_SCRIPT_BYTES, MAX_SCRIPTS, STALE_AFTER, ScriptHost, ScriptSettings, ScriptStatus,
    StatsRead, account_file_name, account_script_text, script_name_problem,
};
use ram_core::settings::RemoteScope;
use ram_core::traits::VaultData;
use ram_core::{AccountId, ApiError, Event, SecretString, Severity, StateKind, UserId, WatchError};
use ram_watch::workspace;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use super::{Clients, blocking, lock};
use crate::{Engine, EngineError, store};

/// How often the scripts are looked at again when no setting changed.
const SYNC_EVERY: Duration = Duration::from_secs(30);
/// The least time between two questions to the condition endpoint about one
/// account.
const ASK_EVERY: Duration = Duration::from_secs(60);

/// What was seen of the files of one client.
struct Seen {
    process: ProcessKey,
    /// The newest server time the heartbeat named, and when it last moved on.
    beat: Option<(OffsetDateTime, Duration)>,
    moved: bool,
    /// The stats file as last read, and when a write was last seen.
    file: Option<(SystemTime, Vec<u8>)>,
    wrote: Option<Duration>,
}

impl Seen {
    fn new(process: ProcessKey) -> Self {
        Self {
            process,
            beat: None,
            moved: false,
            file: None,
            wrote: None,
        }
    }

    /// Freshness comes from the server's time moving on between two looks,
    /// timed on the awake clock. The PC's clock has no part in it.
    fn heartbeat(
        &mut self,
        time: Option<OffsetDateTime>,
        unreadable: bool,
        awake: Duration,
    ) -> Heartbeat {
        if let Some(time) = time {
            match self.beat {
                None => self.beat = Some((time, awake)),
                Some((last, _)) if time > last => {
                    self.beat = Some((time, awake));
                    self.moved = true;
                }
                Some(_) => {}
            }
        }
        match self.beat {
            None if unreadable => Heartbeat::Unreadable,
            None => Heartbeat::NotSeen,
            Some((_, at)) if awake.saturating_sub(at) > STALE_AFTER => Heartbeat::Stale,
            Some(_) if self.moved => Heartbeat::Fresh,
            Some(_) => Heartbeat::Waiting,
        }
    }

    /// The stats, when a write of them was seen recently.
    fn stats(
        &mut self,
        found: Option<Result<(SystemTime, Vec<u8>), &'static str>>,
        awake: Duration,
    ) -> (StatsRead, Option<Stats>) {
        let (written, bytes) = match found {
            None => return (StatsRead::NotSeen, None),
            Some(Err(why)) => return (StatsRead::Unreadable(why.to_owned()), None),
            Some(Ok(found)) => found,
        };
        let stats = match serde_json::from_slice::<Stats>(&bytes) {
            Ok(stats) => stats,
            // Only the place: the message could quote the file.
            Err(error) => {
                let why = format!("Not as expected at line {}.", error.line());
                return (StatsRead::Unreadable(why), None);
            }
        };
        let now = (written, bytes);
        if self.file.as_ref().is_some_and(|before| *before != now) {
            self.wrote = Some(awake);
        }
        self.file = Some(now);
        match self.wrote {
            None => (StatsRead::Waiting, None),
            Some(at) if awake.saturating_sub(at) > STALE_AFTER => (StatsRead::Stale, None),
            Some(_) => (StatsRead::Fresh, Some(stats)),
        }
    }
}

/// The server time a heartbeat of `username` names.
fn beat_time(bytes: &[u8], username: &str) -> Option<OffsetDateTime> {
    let beat: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let ours = beat["playerName"].as_str()?.eq_ignore_ascii_case(username);
    ours.then(|| OffsetDateTime::parse(beat["time"].as_str()?, &Rfc3339).ok())?
}

/// The per-account files to write, one per account and script that runs for
/// it, while the setting is on. Nothing while it is off.
fn placed_files(data: &VaultData) -> Vec<(String, String)> {
    let scripts = &data.settings.scripts;
    if !scripts.per_account_on() {
        return Vec::new();
    }
    let mut files: Vec<(String, String)> = Vec::new();
    for record in &data.accounts {
        let account = &record.account;
        for script in &scripts.library {
            if script.accounts.contains(&account.id) {
                files.push((
                    account_file_name(account.id, script.id),
                    account_script_text(account.user_id, &script.name, &script.body),
                ));
            }
        }
    }
    files
}

#[derive(Default)]
struct Inner {
    status: ScriptStatus,
    seen: HashMap<AccountId, Seen>,
    /// The settings the folders were last brought in line with, and when.
    synced: Option<(ScriptSettings, Duration)>,
    /// Folders written to, with their roots, so that they are cleared once they
    /// are no longer approved.
    folders: HashSet<(PathBuf, PathBuf)>,
    asked: HashMap<AccountId, Duration>,
    /// Whether it was said that a folder could not be cleared.
    said_left: bool,
}

#[derive(Default)]
pub(crate) struct State {
    env: OnceLock<(PathBuf, Arc<dyn HostControl>)>,
    inner: Mutex<Inner>,
    /// Clients whose goal was met: their account's turn is over.
    met: Mutex<HashMap<AccountId, ProcessKey>>,
    endpoint_failed: AtomicBool,
    /// One sync at a time: they share the temporary files.
    syncing: tokio::sync::Mutex<()>,
}

fn refused(why: &'static str) -> EngineError {
    ApiError::InvalidInput(why).into()
}

/// One running client, and what is needed to judge it.
struct Subject {
    id: AccountId,
    process: ProcessKey,
    username: String,
    user: UserId,
    eligible: bool,
    goal: Option<GoalProfile>,
}

/// The script folders of a host, each with the root it must stay in.
fn folders_of(host: &ScriptHost) -> impl Iterator<Item = (PathBuf, PathBuf)> + '_ {
    let folders = host.autoexec.iter();
    folders.map(|folder| (host.root.clone(), folder.clone()))
}

/// What the workspaces hold for one account.
struct Found {
    beat: Option<OffsetDateTime>,
    unreadable_beat: bool,
    stats: Option<Result<(SystemTime, Vec<u8>), &'static str>>,
}

fn look(hosts: &[ScriptHost], username: &str) -> Found {
    let mut found = Found {
        beat: None,
        unreadable_beat: false,
        stats: None,
    };
    for host in hosts {
        let Some(folder) = &host.workspace else {
            continue;
        };
        // Two hosts may hold a file of one account: the newest counts.
        match workspace::read(&host.root, folder, username, ".heartbeat.json") {
            Some(Ok((_, bytes))) => match beat_time(&bytes, username) {
                Some(time) => found.beat = found.beat.max(Some(time)),
                None => found.unreadable_beat = true,
            },
            Some(Err(_)) => found.unreadable_beat = true,
            None => {}
        }
        if let Some(stats) = workspace::read(&host.root, folder, username, ".stats.json") {
            let newer = match (&found.stats, &stats) {
                (None | Some(Err(_)), _) => true,
                (Some(Ok((old, _))), Ok((new, _))) => new > old,
                _ => false,
            };
            if newer {
                found.stats = Some(stats);
            }
        }
    }
    found
}

impl Engine {
    /// Gives access to script hosts. Without it those settings do nothing.
    /// `local` is `%LOCALAPPDATA%`.
    pub fn scripts_with(&self, local: PathBuf, hosts: Arc<dyn HostControl>) {
        // Given once, at start.
        let _ = self.scripted.env.set((local, hosts));
    }

    fn host_env(&self) -> Result<&(PathBuf, Arc<dyn HostControl>), EngineError> {
        let env = self.scripted.env.get();
        env.ok_or_else(|| refused("Script hosts are not available here."))
    }

    /// Whether the desktop app gave access to script hosts.
    pub(crate) fn has_host_env(&self) -> bool {
        self.scripted.env.get().is_some()
    }

    pub fn script_status(&self) -> ScriptStatus {
        lock(&self.scripted.inner).status.clone()
    }

    /// The known hosts installed here, as they would be approved. Blocks on
    /// the disk in a background task.
    pub async fn find_hosts(
        &self,
    ) -> Result<Vec<(HostKind, PathBuf, Result<ScriptHost, &'static str>)>, EngineError> {
        let local = self.host_env()?.0.clone();
        blocking(move || {
            workspace::installed(&local)
                .into_iter()
                .map(|(kind, root)| {
                    let exe = workspace::program(kind, &root);
                    let host = workspace::discover(kind, &root, exe.as_deref());
                    (kind, root, host)
                })
                .collect()
        })
        .await
    }

    /// Every script of the library, newest name order as saved.
    pub fn script_library(&self) -> Result<Vec<AccountScript>, EngineError> {
        self.store
            .read(|data| data.settings.scripts.library.clone())
    }

    /// Adds a script, or saves the changed one with its id. Refused while the
    /// script is not valid. Files for its accounts follow at once.
    pub async fn save_script(
        &self,
        mut script: AccountScript,
    ) -> Result<AccountScript, EngineError> {
        let name = script.name.trim();
        if let Some(why) = script_name_problem(name) {
            return Err(refused(why));
        }
        if script.body.len() > MAX_SCRIPT_BYTES {
            return Err(refused("A script has at most 64 KB of text."));
        }
        script.name = name.to_owned();
        let kept = script.clone();
        let saved: AccountScript = self
            .change(|data| -> Result<AccountScript, EngineError> {
                let scripts = &mut data.settings.scripts;
                let existing = scripts.library.iter().position(|s| s.id == kept.id);
                let same = scripts
                    .library
                    .iter()
                    .any(|s| s.id != kept.id && s.name.to_lowercase() == kept.name.to_lowercase());
                if same {
                    return Err(refused("There is already a script with that name."));
                }
                if existing.is_none() && scripts.library.len() >= MAX_SCRIPTS {
                    return Err(refused("The script library is full: at most 200 scripts."));
                }
                let known: HashSet<AccountId> =
                    data.accounts.iter().map(|r| r.account.id).collect();
                let mut accounts: Vec<AccountId> = Vec::new();
                for id in &kept.accounts {
                    if known.contains(id) && !accounts.contains(id) {
                        accounts.push(*id);
                    }
                }
                if accounts.len() > MAX_SCRIPT_ACCOUNTS {
                    return Err(refused("A script can be given to at most 10000 accounts."));
                }
                let mut saved = kept.clone();
                saved.accounts = accounts;
                match existing {
                    Some(at) => scripts.library[at] = saved.clone(),
                    None => scripts.library.push(saved.clone()),
                }
                Ok(saved)
            })
            .await??;
        self.sync_scripts().await?;
        Ok(saved)
    }

    /// Removes a script from the library and the files it had for accounts.
    pub async fn delete_script(&self, id: Uuid) -> Result<(), EngineError> {
        self.change(|data| data.settings.scripts.library.retain(|s| s.id != id))
            .await?;
        self.sync_scripts().await
    }

    /// Replaces the accounts a script runs for. Unknown accounts are left out.
    pub async fn set_script_accounts(
        &self,
        id: Uuid,
        accounts: &[AccountId],
    ) -> Result<(), EngineError> {
        let found = self
            .change(|data| -> Result<bool, EngineError> {
                let known: HashSet<AccountId> =
                    data.accounts.iter().map(|r| r.account.id).collect();
                let mut kept: Vec<AccountId> = Vec::new();
                for account in accounts {
                    if known.contains(account) && !kept.contains(account) {
                        kept.push(*account);
                    }
                }
                kept.truncate(MAX_SCRIPT_ACCOUNTS);
                match data
                    .settings
                    .scripts
                    .library
                    .iter_mut()
                    .find(|s| s.id == id)
                {
                    Some(script) => {
                        script.accounts = kept;
                        Ok(true)
                    }
                    None => Ok(false),
                }
            })
            .await??;
        if !found {
            return Err(refused("That script is no longer in the library."));
        }
        self.sync_scripts().await
    }

    /// What a folder the user typed holds.
    pub async fn check_host(
        &self,
        root: PathBuf,
        exe: Option<PathBuf>,
    ) -> Result<ScriptHost, EngineError> {
        blocking(move || workspace::discover(HostKind::Custom, &root, exe.as_deref()))
            .await?
            .map_err(refused)
    }

    /// Approves exactly what was shown. Refused when the folders changed since.
    pub async fn approve_host(&self, shown: ScriptHost) -> Result<(), EngineError> {
        let host = shown.clone();
        let now = blocking(move || workspace::discover(host.kind, &host.root, host.exe.as_deref()))
            .await?
            .map_err(refused)?;
        if now != shown {
            return Err(refused("The folders changed. Look at them again."));
        }
        self.change(|data| {
            let scripts = &mut data.settings.scripts;
            // A folder the new approval leaves out must still be cleared.
            scripts.withdraw(&shown.root);
            scripts.hosts.push(shown);
        })
        .await?;
        self.sync_scripts().await
    }

    /// Takes the approval back and removes Suigin's scripts from the folders.
    pub async fn remove_host(&self, root: &Path) -> Result<(), EngineError> {
        self.change(|data| data.settings.scripts.withdraw(root))
            .await?;
        self.sync_scripts().await
    }

    /// Brings every approved folder in line with the settings, now, and clears
    /// the folders whose approval is gone.
    pub async fn sync_scripts(&self) -> Result<(), EngineError> {
        let _one = self.scripted.syncing.lock().await;
        // Nothing is deleted for a change that is not on disk.
        let saved = self.store.save().await;
        let settings = self.settings()?.scripts;
        let awake = self.clients.as_ref().map(|c| lock(&c.watch).awake());
        let mut folders = lock(&self.scripted.inner).folders.clone();
        let approved: HashSet<(PathBuf, PathBuf)> =
            settings.hosts.iter().flat_map(folders_of).collect();
        folders.extend(approved.iter().cloned());
        folders.extend(settings.retired.iter().flat_map(folders_of));
        // What a server wrote stays only while it may still write.
        let remote = self.settings()?.remote.allows(RemoteScope::Scripts);
        let for_disk = settings.clone();
        let keep = approved.clone();
        let clear = saved.is_ok();
        let placed = self.store.read(placed_files)?;
        let (files, left) = blocking(move || {
            let (mut files, mut left) = (Vec::new(), HashSet::new());
            for pair in folders {
                let wanted = keep.contains(&pair).then_some(&for_disk);
                if wanted.is_none() {
                    if !clear {
                        left.insert(pair);
                        continue;
                    }
                    // A deleted folder holds nothing of ours. With nothing
                    // above the root, its disk may only be unplugged.
                    let parent = pair.0.parent().is_some_and(Path::is_dir);
                    if parent && matches!(pair.1.try_exists(), Ok(false)) {
                        continue;
                    }
                }
                let mut synced = workspace::sync(&pair.0, &pair.1, wanted);
                if wanted.is_some() {
                    // Off means none: what was written for accounts goes.
                    let wanted_files: &[(String, String)] = if for_disk.per_account_on() {
                        &placed
                    } else {
                        &[]
                    };
                    synced.extend(workspace::sync_accounts(&pair.0, &pair.1, wanted_files));
                }
                if wanted.is_some() && !remote {
                    synced.extend(workspace::clear_remote(&pair.0, &pair.1));
                }
                // A script that could not be removed is tried again.
                if wanted.is_none() && !synced.is_empty() {
                    left.insert(pair);
                }
                files.extend(synced);
            }
            files.sort_by(|a, b| a.path.cmp(&b.path));
            (files, left)
        })
        .await?;
        let cleared: Vec<ScriptHost> = settings
            .retired
            .iter()
            .filter(|h| !folders_of(h).any(|pair| left.contains(&pair)))
            .cloned()
            .collect();
        let (changed, say) = {
            let mut inner = lock(&self.scripted.inner);
            let stuck = clear && !left.is_empty();
            let say = stuck && !inner.said_left;
            inner.said_left = stuck;
            inner.folders = approved;
            inner.folders.extend(left);
            inner.synced = Some((settings, awake.unwrap_or_default()));
            let changed = inner.status.files != files;
            inner.status.files = files;
            (changed, say)
        };
        if changed {
            self.emit(Event::ScriptsChanged);
        }
        if say {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: "Suigin's scripts could not be removed from a folder that is no \
                          longer approved."
                    .to_owned(),
                next_step: Some(
                    "Delete the suigin-*.lua files there, or leave it: Suigin tries again."
                        .to_owned(),
                ),
            });
        }
        saved?;
        if !cleared.is_empty() {
            // Not worth a backup: it would push an older one out.
            self.store.stage_progress(|data| {
                let retired = &mut data.settings.scripts.retired;
                retired.retain(|h| !cleared.contains(h));
                true
            });
            self.store.save().await?;
        }
        Ok(())
    }

    fn approved_program(&self, root: &Path) -> Result<PathBuf, EngineError> {
        let hosts = self.settings()?.scripts.hosts;
        let host = hosts.into_iter().find(|h| h.root == root);
        host.and_then(|h| h.exe)
            .ok_or_else(|| refused("No program is approved for this host."))
    }

    async fn on_program<T: Send + 'static>(
        &self,
        root: &Path,
        work: impl FnOnce(&dyn HostControl, &Path) -> Result<T, WatchError> + Send + 'static,
    ) -> Result<T, EngineError> {
        let exe = self.approved_program(root)?;
        let hosts = Arc::clone(&self.host_env()?.1);
        Ok(blocking(move || work(&*hosts, &exe)).await??)
    }

    /// Starts the host's program, unless it is running already.
    pub async fn start_host(&self, root: &Path) -> Result<(), EngineError> {
        self.on_program(root, |hosts, exe| {
            if hosts.running(exe)? {
                Ok(())
            } else {
                hosts.start(exe)
            }
        })
        .await
    }

    /// Ends and starts the host's program. Only ever on the user's request:
    /// clients it is attached to may close.
    pub async fn restart_host(&self, root: &Path) -> Result<(), EngineError> {
        self.on_program(root, |hosts, exe| {
            hosts.stop(exe)?;
            hosts.start(exe)
        })
        .await
    }

    // --------------------------------------------------------------- goals

    /// Saves the goal of an account or group from its JSON text. The error
    /// says where the text is wrong.
    pub async fn set_goal(
        &self,
        owner: ListOwner,
        text: &str,
        enabled: bool,
    ) -> Result<Result<(), String>, EngineError> {
        let profile = match GoalProfile::parse(text) {
            Ok(profile) => profile,
            Err(why) => return Ok(Err(why)),
        };
        self.change(|data| {
            let goals = &mut data.schedules.goals;
            goals.retain(|g| g.owner != owner);
            goals.push(ScriptGoal {
                owner,
                enabled,
                profile,
            });
        })
        .await?;
        Ok(Ok(()))
    }

    pub async fn remove_goal(&self, owner: &ListOwner) -> Result<(), EngineError> {
        self.change(|data| data.schedules.goals.retain(|g| g.owner != *owner))
            .await
    }

    pub fn has_condition_endpoint(&self) -> Result<bool, EngineError> {
        self.store
            .read(|data| data.secrets.condition_endpoint.is_some())
    }

    pub async fn set_condition_endpoint(
        &self,
        url: Option<SecretString>,
    ) -> Result<(), EngineError> {
        if url
            .as_ref()
            .is_some_and(|u| !u.expose().starts_with("https://"))
        {
            return Err(refused("The address must start with https://."));
        }
        self.scripted.endpoint_failed.store(false, Ordering::SeqCst);
        self.change(|data| data.secrets.condition_endpoint = url)
            .await
    }

    /// Whether the account's turn ended because its goal was met.
    pub(super) fn goal_was_met(&self, account: AccountId) -> bool {
        lock(&self.scripted.met).contains_key(&account)
    }

    fn subjects(&self, clients: &Clients) -> Result<Vec<Subject>, EngineError> {
        let running: Vec<(AccountId, ProcessKey)> = {
            let tracked = lock(&clients.watch).tracked();
            tracked
                .into_iter()
                .filter_map(|t| Some((t.account?, t.process)))
                .collect()
        };
        self.store.read(|data| {
            running
                .into_iter()
                .filter_map(|(id, process)| {
                    let account = &store::find(data, id)?.account;
                    let goal = data.schedules.goal_of(account);
                    Some(Subject {
                        id,
                        process,
                        username: account.username.clone(),
                        user: account.user_id,
                        eligible: account.state.kind == StateKind::Ok,
                        goal: goal.map(|g| g.profile.clone()),
                    })
                })
                .collect()
        })
    }

    /// Keeps the scripts in place, reads what they wrote and judges goals.
    /// Nothing here closes a client for a stale file.
    pub(super) async fn run_scripts(self: &Arc<Self>, clients: &Clients, awake: Duration) {
        // Only the desktop app looks after script hosts.
        if self.scripted.env.get().is_none() {
            return;
        }
        let Ok(settings) = self.settings().map(|s| s.scripts) else {
            return;
        };
        let due = {
            let inner = lock(&self.scripted.inner);
            match &inner.synced {
                Some((last, at)) => *last != settings || awake.saturating_sub(*at) >= SYNC_EVERY,
                None => !settings.hosts.is_empty() || !settings.retired.is_empty(),
            }
        };
        if due && let Err(error) = self.sync_scripts().await {
            self.warn(Severity::Warning, &error);
        }
        let Ok(subjects) = self.subjects(clients) else {
            return;
        };
        // Forgotten with its client, or once the mark is taken away.
        if let Ok(done) = self.store.read(|data| {
            let accounts = data.accounts.iter().map(|r| &r.account);
            let done = accounts.filter(|a| a.state.kind == StateKind::Done);
            done.map(|a| a.id).collect::<HashSet<_>>()
        }) {
            lock(&self.scripted.met).retain(|id, process| {
                let running = subjects
                    .iter()
                    .any(|s| s.id == *id && s.process == *process);
                running && done.contains(id)
            });
        }
        let hosts = settings.hosts;
        let names: Vec<String> = subjects.iter().map(|s| s.username.clone()).collect();
        let found = if hosts.is_empty() {
            Vec::new()
        } else {
            let read = blocking(move || names.iter().map(|n| look(&hosts, n)).collect()).await;
            read.unwrap_or_default()
        };
        let mut found = found.into_iter();
        let mut met = Vec::new();
        let mut ask = Vec::new();
        let changed = {
            let mut inner = lock(&self.scripted.inner);
            let mut accounts = HashMap::new();
            for subject in &subjects {
                let seen = inner
                    .seen
                    .entry(subject.id)
                    .or_insert_with(|| Seen::new(subject.process));
                if seen.process != subject.process {
                    *seen = Seen::new(subject.process);
                }
                let mut says = AccountScripts::default();
                let mut stats = None;
                if let Some(files) = found.next() {
                    says.heartbeat = seen.heartbeat(files.beat, files.unreadable_beat, awake);
                    (says.stats, stats) = seen.stats(files.stats, awake);
                }
                if let Some(goal) = subject.goal.as_ref().filter(|_| subject.eligible) {
                    let passed = if !goal.checks_stats() {
                        true
                    } else if let Some(stats) = &stats {
                        let missing = goal.missing(stats);
                        if !missing.is_empty() {
                            says.goal = Some(format!("Not met: {}", missing.join(", ")));
                        }
                        missing.is_empty()
                    } else {
                        says.goal = Some("Waiting for fresh stats".to_owned());
                        false
                    };
                    if passed && !goal.ask_endpoint {
                        met.push((subject.id, subject.process));
                    } else if passed {
                        says.goal = Some("Asking the condition endpoint".to_owned());
                        let last = inner.asked.get(&subject.id);
                        if last.is_none_or(|&at| awake.saturating_sub(at) >= ASK_EVERY) {
                            inner.asked.insert(subject.id, awake);
                            ask.push((subject.id, subject.process, subject.user));
                        }
                    }
                }
                accounts.insert(subject.id, says);
            }
            inner.seen.retain(|id, _| accounts.contains_key(id));
            let changed = inner.status.accounts != accounts;
            inner.status.accounts = accounts;
            changed
        };
        if changed {
            self.emit(Event::ScriptsChanged);
        }
        for (account, process) in met {
            self.complete_goal(account, process).await;
        }
        for (account, process, user) in ask {
            self.ask_endpoint(account, process, user);
        }
    }

    /// Asks in the background, so that a slow reply holds nothing up. Only the
    /// Roblox user ID is sent.
    fn ask_endpoint(self: &Arc<Self>, account: AccountId, process: ProcessKey, user: UserId) {
        let url = self
            .store
            .read(|data| data.secrets.condition_endpoint.clone());
        let notifier = self.scheduled.notifier.get().cloned();
        let engine = Arc::downgrade(self);
        tokio::spawn(async move {
            let answer = match (url, notifier) {
                (Ok(Some(url)), Some(notifier)) => {
                    let body = serde_json::json!({ "user_id": user.0 }).to_string();
                    notifier.condition(&url, &body).await
                }
                _ => None,
            };
            let Some(engine) = engine.upgrade() else {
                return;
            };
            let failed = answer.is_none();
            let before = engine
                .scripted
                .endpoint_failed
                .swap(failed, Ordering::SeqCst);
            if failed && !before {
                engine.emit(Event::Notice {
                    severity: Severity::Warning,
                    message: "The condition endpoint gave no usable answer, so the goal is \
                              not met."
                        .to_owned(),
                    next_step: Some("Check its address under Schedules, Goals.".to_owned()),
                });
            }
            if answer == Some(true) {
                engine.complete_goal(account, process).await;
            }
        });
    }

    /// Marks the account as done, once. The timed switch of its group, when
    /// on, then takes its next turn as soon as another account can start.
    async fn complete_goal(self: &Arc<Self>, account: AccountId, process: ProcessKey) {
        // Judged again: it may have been kicked, or the goal switched off.
        let still = self.store.read(|data| {
            store::find(data, account).is_some_and(|r| {
                r.account.state.kind == StateKind::Ok
                    && data.schedules.goal_of(&r.account).is_some()
            })
        });
        // A kicked account is left for the user to look at.
        let kicked = self.clients.as_ref().is_some_and(|clients| {
            let kicked = super::schedules::kicked(clients);
            kicked.iter().any(|(id, _)| *id == account)
        });
        if !matches!(still, Ok(true)) || kicked {
            return;
        }
        if let Err(error) = self.mark_done(&[account], true, "goal_met").await {
            self.warn(Severity::Warning, &error);
            return;
        }
        lock(&self.scripted.met).insert(account, process);
        self.emit(Event::Notice {
            severity: Severity::Info,
            message: format!(
                "{} reached its goal and was marked as done.",
                self.public_name(account)
            ),
            next_step: None,
        });
    }
}

#[cfg(test)]
#[path = "script_tests.rs"]
mod tests;
