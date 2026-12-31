# Changelog

The format is [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.2.3] - 2026-12-31

### Added

- On the Groups page, under Performance: **Split the processors** gives each open client of the group an even share of this
  PC's processors (an account with its own limit, in Edit, keeps it), and **Frame rate cap** sets one for the group's
  clients that have none of their own (5 to 240; the default cap in Settings, Launching applies after it). Both can be set
  in the config editor under the group's section. Opening or closing one of the group's clients shares the processors out
  again.

## [1.2.2] - 2026-12-30

### Changed

- The **Scripts** page appears in the sidebar only once a script host folder is approved in Settings, Scripts. Without one
  it is not listed, Ctrl+6 does nothing, and the command palette does not offer it; Settings says to approve a folder
  first. Removing the last approved host hides the page again and leaves it for Accounts. Its shortcut, when shown, is
  Ctrl+6.

## [1.2.1] - 2026-12-30

### Changed

- Stopping a client in the app (Close client, Close all, the Running row, the close hotkey, the API and remote) ends that
  one process at once instead of asking Roblox to close. The watcher's own closes (hung, never joined, disconnected,
  memory, timed) still ask the window first. The tray process is never ended this way.

### Added

- **Scripts** page in the sidebar (Ctrl+5): keep scripts in the app in the same editor as Config, write or import them
  from `.lua`/`.luau` files, and give each one the accounts whose client runs it. Nothing runs until **Run scripts in your
  accounts' clients** is on in Settings, Scripts, behind its own notice. Then Suigin writes `suigin-account-*.lua` into
  the autoexec folder of the approved script host for each account it is given to; every client loads it and only the
  right account runs it. Your own files there are kept. Unverified on live Roblox.

### Fixed

- The account menu is no longer cut off at the edge of a small window: it opens in a window of its own.

## [1.2.0] - 2026-12-29

Saved sessions are now part of Groups. Old sessions become groups of the same name when the account file opens
(`Name 2` if a group of that name holds other accounts).

**Warning:** version 1.1.0 can still open the account file, but saving there loses the new group settings and the
extra groups of accounts.

### Added

- An account can be in several groups.
- A group can hold a game per account, window positions, a hotkey and the group its replacements come from.
- Notices are cards in the bottom right corner that stack and open under the pointer. Plain news goes away after five
  seconds; warnings and errors stay until dismissed.
- **Config** in Settings: the ordinary settings and those of every group as text, in an editor with colours, find and
  replace, a minimap and marks on what is wrong. Secrets and settings with a notice are not in it.
- **Privacy** in Settings, off by default: takes account traces out of `RobloxCookies.dat` and `appStorage.json` before
  a launch, after the last client closes and at unlock, never while a client is open. Resetting Roblox's install IDs and
  closing its idle tray process are separate switches with their own notices. Not yet confirmed on live Roblox.
- Browser sign-ins can use an empty profile each time, an account's browser can be cleared when its window closes or from
  its menu, and profiles of accounts that are gone can be deleted. **Open a temporary browser** leaves nothing behind.
- Search the settings: a box above the tabs finds a setting by name, description or keyword, and Ctrl+K lists them as
  "Settings: …".
- `suigin mcp` lets an AI assistant that speaks MCP see your accounts and clients and, if you allow it, start and close
  games. It works through the local API, so its permissions and audit log apply.
- **Protect** an account: nothing unattended closes, restarts, starts, renews or removes it, Ctrl+A and **Close all** leave
  it out, and an action on a selection that includes it asks first.
- **History** on the Running page: launches, disconnects, watcher closes, rejoins, rotation and sign-in checks with
  their reasons, searchable. On by default, on this PC only, at most 500 entries and 14 days. It holds no names or server
  links, and can be cleared or turned off.
- **Edit selected** changes the group, FPS cap, priority, processors, sound and watcher rules of several accounts at once.
- **Export** chosen accounts to a password-encrypted file and import them elsewhere, after a preview. Sign-ins and
  passwords are left out unless ticked; accounts already listed are not changed.
- A refused cookie shows why, as far as Roblox says, and can be added anyway. Such an account is not launched.
- Looking up a username also finds banned users.
- **Join an account's server** from the account menu, when presence shows it.
- Show, minimise and close an account's client from its menu.
- **Check all sign-ins** in Settings, General and in Ctrl+K.
- Optional, off by default: double-click to launch, keep the PC awake while there is work, and notifications for failed
  launches, watcher closes, rejoins that give up, rotation, goals, finished groups and security checks.
- A group can arrange its windows once after it is launched. Off by default; **Fit to screen** wins.
- Start a `RobloxPlayerBeta.exe` of your choice, in Settings, Launching. Off until you accept a notice.
- The launch bar can save the typed game and server as a named favourite. Private server links are masked in the
  favourite dialog.
- A group can pick a public server for its accounts: best fit, fullest, emptiest or random, optionally in one region.
  Off by default.
- **Fit to screen** for a group: its windows are square and fill the screen from left to right, then down, with a choice
  of windows per row and monitor.
- Groups can be made, renamed and deleted, also from the clients running now.
- `suigin group list` and `suigin group launch <name>`.
- `GET /v1/groups`, `POST /v1/groups/launch`, and `groups` on every account of the local API.

### Changed

- **Arrange** on a group moves only the windows of clients launched from that group. On the Running page it still moves all.
- **Breaking:** the remote `switch_account` payload `{"session": "uuid"}` is now `{"launch": "group name"}`.
  `{"group": "name"}` still switches a group.
- The `Group` filter of the old-style API routes finds every member of a group, not only those listed under it.

### Removed

- The Sessions page.
- **Breaking:** `GET /v1/sessions` (use `GET /v1/groups`) and `POST /v1/sessions/{id}/start` (use
  `POST /v1/groups/launch` with `{"group": "name"}`).
- **Breaking:** `suigin session list` (use `suigin group list`) and `suigin session start` (use
  `suigin group launch`).

### Fixed

- A client whose sign-in Roblox refused for too many sign-ins was taken for one you closed and never rejoined. It is
  now rejoined, and launches are a minute apart for at least ten minutes. Such a refusal does not use up a rejoin
  attempt; the wait grows instead, up to 15 minutes. Unverified live.
- A rejoin that never showed a client was not tried again.
- Rejoin knows where an account was after Suigin itself restarts.

## [1.1.0] - 2026-12-29

### Added

- **WebShare residential** as a source for session-check proxies, next to a pasted list: one exit per account, a session
  number never reused, the key kept in the vault, and a loopback relay for the gateway's Roblox hostname limit. Off by
  default behind the proxies notice. Unverified live.
- A **Groups** page: a default place per group, **Launch group**, and named server pools of places and private
  server links that a group or a saved session joins round-robin or by the server assigned to each account.
- **Replace finished accounts**, per group and per session, off by default: when an account is marked done its client
  is closed and the next one starts in its place. The account can be moved to a done group.
- `POST /v1/accounts/done` with `user_id` or `username`, for a script running in the game to report its account.
- **Settings > Remote**, off by default: let a server you run send commands to the app over HTTP long-poll, a
  WebSocket or Socket.IO, with separate permissions for managing, settings, scripts, cookies and restarting the PC.
  The token is sent only to the address it was saved for, scripts the server wrote are removed with its permission,
  and every cookie it reads is shown. See [docs/remote.md](docs/remote.md). Tried against mock servers only.
- `suigin-service.exe`, an optional Windows service an administrator installs to start and stop the app, with an
  opt-in that sets UAC to never notify and puts it back.
- **From a file…** in the cookie dialog: choose a text file of cookies to read into the field, as if pasted.
- **Call a sign-in old** in General settings: after how many days a session check says so (30, as before), or never.
- `suigin done` and `suigin undone`, and `POST /v1/accounts/{id}/done`, so that other programs can mark an account
  as finished.
- **Create free server** for a game's private servers, asked about every time. Suigin never pays for one.
- Removing finished accounts by itself, after their clients are closed and a backup is made. Off by default.
- A place list for all accounts, and place lists as JSON files.
- **Suspend a client after launch**, for up to 30 seconds. Off by default.
- Starting an FPS unlocker of another maker while clients run: a folder and program name you give, no arguments,
  never closed. Off by default, behind a notice.
- Hiding the minimise and maximise buttons of client windows. Off by default.
- Per account: leave it out of the watcher's closing rules and timed restarts, or never read its client's memory.
- Sending error reports to your own `https` address, with an optional token: the fields of the report you can copy,
  at most one batch every 30 seconds and three retries. Off by default, behind a notice.
- The mainboard and first disk model in **Settings > About**. Read and shown only.
- A multi-instance helper program of your choice: told when it is not running, started when you press.
- A beta check for an experience's ban before a launch. Off by default.
- **Scripts** settings, off by default: approve the folders of a script host (Volt, Seliware, Wave, Potassium or your
  own), keep a heartbeat and a stats script in them, see what they report, and start or restart the host. A tracker or
  game change loader is a separate opt-in with its own notice.
- **Goals** on the Schedules page: an account whose stats pass every check is marked as done, and its group's timed
  switch moves on. A goal can also ask your own `https` endpoint.
- **Captcha** settings, off by default: answer a proof-of-work check met while launching, hand a captcha to a
  third-party solver you configure (it receives the account cookie; separate notice), and post statuses without
  cookies to your own `https` address. Anything else still stops and asks you. The challenge, solver and status
  details are mostly unverified on live Roblox.

### Changed

- A bulk session check waits as long as Roblox asks after a rate limit, up to 24 hours, instead of at most five
  minutes. It can be cancelled during the wait.
- Server list pages are read no faster than the queue delay, and you are told once when no server could be picked.
- The timed switch keeps a turn's progress when Suigin is restarted. Time while Suigin is closed is not counted.

### Fixed

- A security check met by the experience ban check now stops the launch instead of being logged and passed by.

- Restoring or recovering a backup now turns off the settings that need a notice first, as an import does.
- Restoring, recovering or importing settings also removes Suigin's scripts from the folders that were approved.
- A save that fails while finished accounts are removed no longer keeps their browser profiles or says they were kept.
- The backup made before finished accounts are removed is kept apart from the ten ordinary ones; the newest 50 such
  backups stay.
- Marking an account as done through the local API also needs "Start games" while its group's timed switch or removing
  finished accounts is on.
- A done mark no longer replaces an expired, restricted, security check or failed launch state.
- Removing by itself leaves accounts whose client shows a kick or ban, and groups whose timed switch was stopped.
- A done account that is still running hands its turn on at once.
- A met goal is sent to the completion webhook as `goal_met`, not `marked_done`.
- A suspended client that Windows will not resume is tried again, and you are told.

## [1.0.0] - 2026-12-28

The first release. Launching, game tracking, the server list and the signed-in browser have been tried on live
Roblox. Most other features have been tested only against a mock server; `docs/manual-tests.md` lists them.

### Added

- **Show regions** on the server list: where each server is, named by an IP lookup service you enter. Off by
  default, only on a press, with a region order and a format you can change. There is no default service.
- Pasting up to 20 `username:password` lines. Each opens Roblox's sign-in page with the two typed in, one window
  at a time. You press Log in and complete any check. Not yet tried on live Roblox.
- A Schedules page: place lists for an account or a group, and a timed switch per group that closes the running
  client and starts the next account. The switch is off by default and stops, without starting another account,
  after a ban, a restriction, a security check or a failed launch.
- A completion webhook, told when an account is switched or marked as done, and test messages for saved webhooks.
- A new join code for a private server you own.
- **Remove finished accounts**, which makes a backup first.
- A least time between two launches of the same account, off by default.
- A fixed size for client windows, and windows per row, gap and order for the arranged grid.
- Optionally the username, or the alias, in each client's window title.
- Global hotkeys to close the client in front and to arrange windows.
- A processor limit and mute for clients, for all accounts or one.
- A status post to the Discord webhook now and then, with counts and load and no names.
- The PC's processor, memory, Windows build and graphics card in About, and an error report to read, copy or
  save. Nothing is sent.
- All of the above that changes anything is off by default.
- Rules that close a client whose window stops responding, one that never joins a game, and the biggest one when
  the PC's memory is nearly full. Timed restarts, for all accounts or one, and timed minimising and closing. All
  off by default.
- One row per client with its window, log and presence, and the reason it was closed.
- A status line of counts in the window title and tray tooltip, `suigin status` and `GET /v1/status`.
- Account states (expired, restricted, needs a security check, launch failed, done), with their reason and age.
  Signed-out and restricted accounts are not launched.
- Session checks of several accounts run a few at a time, show progress, wait out rate limits and can be stopped.
- Pasting `username:cookie` and `username:password:cookie` lines, besides bare cookies.
- Automatic renewal of old sign-ins, off by default. It signs out every other device and is not yet confirmed
  on live Roblox.
- Encrypted account storage, protected by your Windows sign-in or a password, with atomic saves and backups.
- Import from Roblox Account Manager's files, which are never changed.
- A desktop window for accounts: groups, search, notes and custom fields, session health and presence, Quick Log In
  and settings.
- Joining games through a launch queue that spaces launches out and retries only what failed, with optional running
  of several clients at once (off by default).
- Watching running clients, with rules for closing and relaunching them.
- Saved sessions with window layouts, notifications, account tools, and a server list to choose from.
- Signed updates, checked for and installed from About.
- Portable zip and per-user installer packaging.
- **Open browser at…**: a Roblox address, group link or group ID, opened signed in as each selected account. Joining
  a group is still a button you press in the window.
- **Copy**, **Launch link**: the `roblox://` link of a game, server or private server, which signs nobody in.
