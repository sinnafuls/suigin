# Changelog

The format is [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Nothing has been released. A first try on live Roblox worked for launching and browsing games; most features have
not been tried there.

### Fixed

- Presence is asked for as a signed-in account, because Roblox now refuses it otherwise. The refusal was shown as
  "This account is signed out" although the account was fine.
- "Remove" is in line with "Launch", the lines above them meet, and a long sign-in state no longer pushes the side
  panel out of place.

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
- Engine support, without screens yet, for saved sessions, window layouts, notifications, account tools and server
  choice.
- A library for signed updates, not yet offered by the window.
- Portable zip and per-user installer packaging.
- **Open browser at…**: a Roblox address, group link or group ID, opened signed in as each selected account. Joining
  a group is still a button you press in the window.
- **Copy**, **Launch link**: the `roblox://` link of a game, server or private server, which signs nobody in.

### Fixed

- A frame rate cap that a closing client wrote back is restored once no client runs.
- Another program's window can no longer make Suigin exit at start as if it were already open.
