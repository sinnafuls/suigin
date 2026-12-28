# Changelog

The format is [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

Nothing has been released, and nothing has been tried against live Roblox.

### Added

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
