# Architecture

Rust workspace, Windows 10/11 x64. `ram-core` holds the contracts; every other
crate depends on it and is tested against `ram_core::mock`.

```
ram-app   ram-cli   ram-server      front ends
      \      |      /
        ram-engine                  orchestration, owns state and the event bus
   /     |      |      |      \
vault   api   launch  watch  browser
   \     |      |      |      /
             ram-core               types, errors, Secret, traits, events
```

`ram-captcha` is a pure crate used by `ram-engine`: challenge classification, the proof-of-work arithmetic and the
reply formats of solvers. It depends only on `ram-core` and does no input or output.

`ram-vault`, `ram-api`, `ram-launch`, `ram-watch` and `ram-browser` never depend
on each other. Only `ram-engine`, `ram-app` and `ram-cli` join them together.

## Entry points

Constructors the engine and front ends rely on. Errors are the `ram-core` types.

| Crate | Public items |
|---|---|
| `ram-vault` | `FileVault::new(dir: PathBuf)` implements `Vault`; `LegacyFiles::new()` implements `LegacyImporter` |
| `ram-api` | `RobloxClient::new(Endpoints, Arc<dyn CookieSink>) -> Result<Self, ApiError>` implements `RobloxApi`; `Endpoints::default()` is live Roblox, `Endpoints::all_at(url)` sends everything to one test server |
| `ram-launch` | `WindowsLauncher::new(LaunchSettings)` with `set_settings(&self, LaunchSettings)` implements `ClientLauncher`; `NamedObjectGuard::new()` implements `SingletonGuard`; `queue::LaunchQueue` |
| `ram-watch` | `WindowsProcesses::new()` implements `ProcessControl`; `logs::LogTracker`; `rules` (close rules), `relaunch::RelaunchTracker`, `layout` |
| `ram-browser` | `BrowserHost` starts the WebView2 helper process |
| `ram-captcha` | `classify`, `PowChallenge`, `TimeLock`, `solver_status`, `omocaptcha` |
| `ram-engine` | `Engine`, the only object front ends talk to |
| `ram-server` | `start(Arc<Engine>, Options) -> Result<Handle, StartError>`, see `local-api.md` |
| `ram-mcp` | `serve(input, output, &impl LocalApi)`: the Model Context Protocol, one JSON-RPC message a line. Depends on no other crate of the workspace and holds no token; `ram-cli` implements `LocalApi` with its API client (`suigin mcp`) |
| `ram-companion` | `run(&dyn Connect, &dyn Handler, report)`: transport only; `ram-server::RemoteHandler` maps commands to engine calls, see `remote.md` |
| `ram-service` | `suigin-service.exe`, and `service_state()` for the settings page |
| `ram-update` | `Updater`, `recover(exe)`, `updates_enabled()`, see `releasing.md` |

## Rules

- Front ends never block on I/O. They call `Engine`, which runs on a background
  tokio runtime, and render from `Event`s.
- `Account` has no secrets. `AccountRecord` and `Credential` do, and stay inside
  the engine, vault and API client.
- A rotated cookie reaches the engine through `CookieSink`, with the cookie its
  request was sent with, and is saved at once. A reply that is older than the
  stored cookie is dropped.
- A missing `vault.ram` beside backups is damage, never a first run. Recovering
  and starting over move files aside and delete nothing.
- Endpoints live in `ram-api/src/endpoints.rs`, log patterns in
  `ram-watch/src/patterns.rs`. A Roblox change should touch one of them.
- `unsafe` only in modules named `win`, which carry `#![allow(unsafe_code)]`;
  every block has a `SAFETY` comment.
- No `unwrap`, `expect` or `panic!` outside tests. Clippy enforces it.
- Time, randomness and OS access are passed in wherever a test needs to control
  them. Tests do not sleep for real delays.
- Waits and limits are counted in steady time (`ram_core::clock`), so changing
  the PC's clock cannot cause a burst. Quiet hours use local wall time. Times
  compared with Roblox's are corrected by the `Date` of replies already
  received.
- Timers for running clients count only the time between scans
  (`ram_watch::ages`). A gap of more than 30 s over the scan interval, such as
  sleep, counts as one interval and ends every "not responding" streak.
- A client is closed only through `ProcessControl::close`, at most once and for
  one reason per scan. A rule's close asks the window first (`WM_CLOSE`) and
  ends the process only if it stays open. A stop the user asked for (Close
  client, Close all, the close hotkey, the API and remote, a rotation or done
  hand-over) goes through `ProcessControl::kill` instead: it ends that one
  process at once and never asks the window, but still refuses Roblox's tray
  process. Log silence never closes anything, and neither does a missing log.
  Presence is shown and never taken as proof of a local client.
- A close for a fault (disconnected, low memory, wrong title, not responding,
  never joined, PC memory) goes to `RelaunchTracker`. One for a choice of the
  user (at home, instance limit, timed close, timed restart) does not. A timed
  restart queues its own launch; only if that fails do the relaunch limits take
  over, and with relaunching off the user is told instead.
- Dependencies used by one crate go in that crate's `Cargo.toml`. The root
  manifest and `ram-core` are changed only by the lead.
- Quick Log In approval takes `PendingApproval` by value, so it cannot be stored
  or replayed. The original could remember the answer and approve a later request
  without asking. Declining sends nothing: there is no evidence that an approving
  session may call `cancel`.

## Behaviour that may surprise you

- With multi-instance off, Roblox closes the running client when another starts.
  So the engine refuses to queue several accounts at once, and does not relaunch
  an account while another account's client runs.
- The launch queue waits as long as `Retry-After` asks, up to 24 hours, even past
  the user's maximum delay.
- All clients share one Roblox settings file, so launches with different frame
  rate caps run one after another. A capped client writes its cap back when it
  closes, so a journal keeps the user's value until no client runs, and it is
  restored once more then. A value Suigin did not write is left alone.
- Titles, CPU sets and sound go through `ClientTuning` (`ram_core::tuning`),
  which the app hands the engine with `Engine::tune_with`. The engine applies
  them after each scan. Title rules judge the title without Suigin's addition.
- Processor limits: an account's own limit (0 for none) wins, then a group that
  splits its processors among its open clients, then the default limit. A split
  gives each client of that group an even share of the logical processors of
  the group's clients, in process order, and is applied again when one opens or
  closes. A group's frame-rate cap is used for its clients that have none of
  their own, before the default cap.
- A fixed window size is applied once to a client this run started. A saved
  position wins over it; "Arrange windows" on the Running page and its
  hotkey move every window; on a group, only those of clients playing for it
  (`playing_in`). "Arrange after launch" tiles a group once, when no account of
  that launch still waits for a window. A group with
  "Fit to screen" wins over both: its windows are moved when their place
  changes, never because the user moved one.
- The error report holds only fields known to be safe: of a log entry its time,
  level, place in the code and, if listed in `report.rs`, its sentence. A new
  warning appears by place alone until its sentence is listed.
- The vault's lock keeps two copies off one data folder. A second start only
  hands over to a window whose process runs the same program.
- Old account dates without an offset are imported as UTC, though the original
  wrote local time. `AccountControlData.json` is not imported.

## Account states and renewal

- A state is saved with the account. Only what Roblox says about the account sets
  `expired`, `moderated` or `needs_security_check`; a network fault, a rate limit
  or an unknown answer never does. A security check is answered by the user,
  unless they turned on answering in Settings, Captcha (see below).
- Renewing a sign-in means signing out every other session, so it needs the
  setting and its accepted notice. The attempt is written to disk before the
  request is sent. When the answer is lost or holds no cookie, the old cookie is
  kept and checked once.
- Session checks alone can go through proxies, when the user turns them on in
  Settings, Proxies and accepts the notice: either a pasted list, or WebShare
  residential, where each account gets its own exit through a loopback CONNECT
  relay (the gateway refuses Roblox hostnames; `rbx-gen/src/relay.rs`). Every
  other Roblox request, and the browser, use the Windows system proxy if one is
  set. Proxy addresses and the WebShare key are secrets in the vault.

## Schedules

- Place lists and timed switches live in the vault (`ram_core::schedule`), as do
  a turn's account and how long it has run, so a restart of the app goes on with
  it. Only awake time seen by the watcher counts.
- A switch writes that at once. Otherwise it is written once a minute of awake
  time and on close, with `Vault::save_progress`, which takes no backup: routine
  progress must not push older versions out.
- The timed switch runs after each scan of the clients and counts the same awake
  time as the other client timers. It closes a client through
  `Engine::close_client`, so no relaunch follows, and only when the next account
  can start at once.
- It never carries on past Roblox's enforcement. An account in play that is
  expired, restricted or asked for a security check, a launch in the group that
  was tried and failed, or disconnect code 267, 268, 524 or 600 turns the group's
  switch off and says so.
- Restoring or recovering a backup and importing turn every switch off, and turn
  off what needs a notice first (`Settings::leave_risky_off`; an import only when
  it brings settings). Unlocking changes neither.
- The completion webhook takes any `https` address, so `ram-app` resolves the name
  itself, refuses it unless every address is public, connects only to those, and
  uses no proxy and no redirect.
- Removing finished accounts saves the vault first, reads that backup back and
  pins it (`Vault::pin_backup`), and removes nothing when that fails. A pinned
  backup is named `removed-<time>.ram`, is not counted among the ten ordinary
  ones, and the newest 50 are kept. A save that fails after the removal leaves the
  accounts removed in memory, so `Engine::gone`, not the result, says what went.
- Automatic removal (off by default) runs after the switches of a scan, only in
  the process that switches by itself: the turn passes on, the clients are
  closed, nothing is left in the queue, then the backup. A failure keeps the
  account until the option is turned off and on again. The window deletes the
  browser profiles (`Engine::take_removed_finished`). An account whose client
  shows a kick or ban, or whose group has a stopped switch, is left until the
  client is closed or the switch is turned on again.
- A running account that is marked done ends its turn at the next scan.
- A place list is looked for under the account, then its group, then
  `ListOwner::Global`. A list file (`ram_core::place_file`) only ever adds to a
  list and never holds private server codes.

## Groups, server pools and rotation

- An account is listed under one group (`Account::group`) and can be in more (`other_groups`). Pools and group
  settings are in the vault (`ram_core::groups`), keyed by the raw group string. Private server codes stay inside
  `JoinTarget`, whose `Debug` hides them, and no API reply or event carries a pool or a group's games. Share links
  are resolved at launch like any other.
- A group launch sends an account to its server of the group's pool, else its game in that group, else its saved
  game, else the group's default place. Round-robin counts the accounts that could be started, running ones included.
- Rejoin and rotation follow the group the account was launched from (`Account::playing_in`). Launched on its own,
  they follow the first of its groups that has that rule on, the listed group first (`Account::rule_groups`).
- Sessions of 1.1.0 and older become groups when the vault is read (`ram-vault/src/sessions.rs`): a group of the
  same name, or `Name 2` when that group holds other accounts. The file still carries an empty `sessions` list,
  which 1.1.0 needs to open it. 1.1.0 drops what it does not know, so saving there loses the newer group settings.
- Only the done mark rotates (`ram-engine/src/clients/rotation.rs`); no state set by Roblox does, and a client that
  shows a kick or ban is left where it is. The group's timed switch, when on, picks the next account itself.
- The next account is the next in list order that is signed in, not running or queued and in the source group. It
  joins the group and gets the finished one's target and window, except for a server assigned to it. It waits while
  the queue is paused, and without multi-instance while another client is open.
- Pending marks are kept in memory only: after a restart nothing is replaced until an account is marked again.
- Automatic removal waits until the replacement is queued. Restoring, recovering and importing turn rotation off;
  unlocking does not.

## Rejoin

- Each account saves where it was last sent, so it can be rejoined after Suigin restarts.
- Roblox can refuse a client's sign-in because too many accounts started (HTTP 429). That client quits with the same
  line as one the user closed, so the sign-in failure in its log is what counts it as a failure and rejoins it. The
  launch queue then keeps launches a minute apart for at least ten minutes, and for as long as launches wait.
- A refused sign-in does not use up an attempt. Each one in a row doubles the wait instead, up to 15 minutes.
- A launch through the `roblox-player:` handler that shows no client within five minutes counts as failed.

## Launch challenges

- With Captcha settings off, a launch asks for its ticket as before; a challenge is `ChallengeRequired`, which marks
  the account `needs_security_check`, stops its group's schedule and offers the account's browser window.
- With them on, `ram-engine/src/challenges.rs` takes over the ticket request only. Proof-of-work is solved on a
  blocking thread that stops when the launch is cancelled. A captcha goes to the third-party solver if that has its
  own accepted notice. At most `max_calls` challenges (never more than 5) are answered per launch.
- Anything else stops as above: unknown types, proof-of-space, unreadable metadata or puzzles, refused answers. A
  ban or a dead cookie met on the way is reported as what it is.
- The solver gets the cookie over the same transport as the completion webhook: `https`, public addresses only,
  checked and pinned, no proxy, no redirect, 10 s to connect and 120 s in all.

## Around a launch

- Suspend after launch (off by default, 30 s at most) suspends once and resumes
  when the steady time is over, before a close, and when the runtime stops. A
  suspended client is not sampled as not responding. One that Windows will not
  resume stays listed, is tried again at every scan and when the app closes, and is said once. If Suigin
  itself is killed in that window, the client stays suspended and has to be closed
  by hand.
- A chosen Roblox client must be an existing `RobloxPlayerBeta.exe` at an absolute
  path on a local drive, links followed. Otherwise the installed one is started
  and this is said once. The registered handler, when chosen, wins over it.
- A group's server strategy applies only to accounts that neither a pool nor
  their own target gives a server. One server is kept per group and place, and
  chosen again when it is full. The order is pure (`ram_core::server_pick`).
- The multi-instance helper is another program the user names. It is found by
  its full path, started only on a press and never closed.
- The experience ban check (beta, off by default) asks at most once per account
  in ten minutes and waits out a rate limit. A failed check never stops a
  launch; a ban fails that launch, which turns a group's switch off. It says
  nothing about the account elsewhere, so the account is not marked restricted.

- The FPS unlocker (off by default) is looked for every 30 seconds while a client
  runs, started if absent with no arguments, and never closed. One that the user
  closes stays closed until no client runs. Its name must be an `.exe` right
  inside the chosen local folder.
- An account's `watch` choices only leave it out: of the closing rules, or of the
  memory check. It still counts towards the most clients.
- Error reports (off by default) are the entries of the report the user can copy,
  taken every 30 seconds into one post from a queue of 100, with three retries. A
  batch that fails is dropped, and sending is never logged. The address and token
  are vault secrets, posted to under the completion webhook's rules.

## Privacy cleanup

- Off until its notice is accepted (`ram_core::privacy`). It empties `RobloxCookies.dat` without reading it and removes
  account entries from `appStorage.json` (`ram-launch/src/privacy.rs`). A file that is not understood is left as it is.
  Neither content is logged or returned.
- Roblox Studio counts as an open client here, and so does a tray process with a window or one that took over a launch.
- It runs before a launch, after the last client closed, once after unlock and on "Clean now"
  (`ram-engine/src/clients/privacy.rs`). `ClientLauncher::clean_traces` holds the lock every launch takes and asks what
  runs inside it, so no client of ours starts in the middle. A process that cannot be identified counts as a client.
- With a client or Roblox's tray process open it stays due. The tray process is ended only with its own accepted notice
  and when nothing else of Roblox runs. A failed cleanup is tried again after a minute and never stops a launch.
- The hold on `RobloxCookies.dat` is let go for the cleanup only and taken again at once.
- Browser profiles: a temporary one, or an account's with "clear" on, is deleted when its helper has ended. What is left
  after a crash goes before the next window. Only folders named like ours, and in use by no window, are ever deleted.

## Script hosts and goals

- Approved hosts and script switches are `ram_core::scripts`, in the settings. Goals are `ram_core::goals`, beside the
  schedules. The condition endpoint is in `AppSecrets`.
- `ram_watch::workspace` is the only code that touches a host's folders. It writes and removes four files named
  `suigin-*.lua` in approved `autoexec` folders, and reads `<username>.heartbeat.json` and `<username>.stats.json`, at
  most 64 KB, from the approved workspace. Local disks only, and no link or junction is followed.
- A script is written beside its target and renamed over it, keeps a byte order mark that was there, and is left alone
  when unchanged.
- A host is added and removed by `approve_host` and `remove_host` only; `set_settings` keeps the list, so that a settings
  draft cannot bring one back. Restore and import approve nothing (`Settings::leave_risky_off`).
- A host whose approval goes, by removal, restore, recovery or an import with settings, moves to
  `ScriptSettings::retired`. Its `suigin-*.lua` files are removed once that is saved, and it stays listed until they are,
  so a later start tries again. Recovery knows only the hosts that are in the backup.
- A remote loader runs for the address its notice showed (`accepted_url`); a changed address turns it off. It is
  unpinned: nothing is downloaded or cached by Suigin.
- A host process is matched by full path (`HostControl`). It is ended only by "Restart".
- **Stale** means no progress for 120 s of awake time (`STALE_AFTER`). A heartbeat is fresh when the server time it names
  moves on between scans; a stats file when its write time or contents do. The PC's clock is not compared with either.
- A stale heartbeat is only shown. It closes nothing, and is not an input to any close rule.
- A goal needs every check to pass on fresh stats; a missing field fails. Then the account is marked done
  (the completion webhook says `goal_met`) and the timed switch, if on, treats the turn as over: it closes the client only
  when the next account can start. An account with an enforcement state or kick code is not marked.
- The condition endpoint is sent `{"user_id": n}` under the completion webhook's rules, at most once a minute for an
  account, and must answer `{"met": true}`.
- A library of the user's own scripts (`AccountScript`) lives in the vault, with the accounts each runs for. The
  Scripts page edits them; `save_script`, `set_script_accounts`, `delete_script` and `remove_accounts` keep it in line,
  and `set_settings` keeps the library, so a stale settings draft cannot change it.
- With `ScriptSettings::per_account_on` (off until its own notice is accepted), `sync_scripts` writes one file per
  account and script, `suigin-account-<account id>-<script id>.lua`, into each approved autoexec folder. Its guard runs
  the script only in the client whose `LocalPlayer.UserId` is the account's; other clients load it and stop. Turning
  the setting off, unassigning, deleting, removing the account or the host removes those files only. A file's name
  carries no user name or secret.
- Only the desktop app does any of this (`Engine::scripts_with`).

## Server regions and password lines

- "Show regions" (`ram-app/src/view/regions.rs`) probes the listed servers, two
  at a time, on a press. A group that names a region also probes when it is
  launched, at most 8 servers for an account. Leaving the page or changing game drops the run.
  Places are cached by IP address in memory only.
- The lookup (`ram-app/src/services/region.rs`) sends the IP address and nothing
  else: `https`, no redirect, no `User-Agent`, 10 s, 16 KB, and never a private,
  loopback or link-local address. It uses the Windows system proxy if one is set.
- A `username:password` line (`ram-app/src/signin_list.rs`) opens the sign-in
  window with both typed in. The helper runs one fixed script, only on
  `https://www.roblox.com/login`, with the values as a JSON argument. It submits
  and presses nothing.
- One window at a time, 20 lines at most, and nothing moves on after a failure
  until the user presses a button. This is on purpose: it must not become a way
  to test lists of credentials.

## Protected accounts, history and exports

- A protected account is left out where something acts by itself: rejoin, restart, watcher rules, message search, timed
  switches, rotation, renewal, automatic removal, and the remote's removals and "close all". The user can still do all of
  it by hand; the window asks first when a selection includes one.
- The history (`ram_core::history`) lives in the vault: typed entries without text from Roblox, logs or errors, 500 at
  most and 14 days. Entries wait in memory for the next save, five minutes at most, so a crash can lose the last ones.
  Restoring a backup keeps the current history.
- Optional notifications are made from the same typed values. The same one about an account is held for ten minutes.
- An account export (`ram-vault/src/export.rs`) is its own format with the vault's primitives: Argon2id and
  XChaCha20-Poly1305, the header authenticated. Imported accounts arrive without automation, and not in a group that
  rotates or switches by itself.
- Staying awake is a request to Windows held by one thread (`ram-watch/src/power.rs`). It ends with the app.

## Data

`%LOCALAPPDATA%\suigin\` holds `vault.ram`, `backups\`, `logs\` and
`browser\<account id>\`. Files of the original app are only ever read.
