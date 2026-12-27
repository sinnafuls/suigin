# UI feature list for design

Everything the app will show, for whoever designs it. No other file is needed.

**The app.** A Windows 10/11 desktop app for one person who owns many Roblox
accounts, plays a different game on each, and uses it every day. The main jobs:
find an account, start it in a game, see what is running, fix what broke.

**Status:** `built` = works in the current plain UI. `engine` = the logic exists,
no screen yet. `planned` = neither exists yet. Design all three.

## Constraints

- Built in Rust with egui, not HTML/CSS. Prefer flat fills, borders, simple
  shadows and rounded corners. Avoid background blur, blend modes and
  complicated animation.
- Default window 1180 x 720, minimum 820 x 480. Must work at 100-200 % scaling.
- The account list must stay readable and fast with 500 accounts: fixed row
  heights, dense rows.
- Dark and light themes. Users can edit five colours: background, surface, text,
  accent, border. Everything else must derive from those, plus fixed colours for
  success, warning and error.
- Fonts: ones that ship with Windows, or an open font whose licence is
  compatible with GPL-3.0. Same for icons.
- Never show state by colour alone. Every action needs a keyboard path and a
  visible focus state.
- No Roblox logos or brand assets.

## 1. Start and unlock

| Feature | Status |
|---|---|
| First run: protect accounts with Windows sign-in, or with a password (entered twice) | built |
| First run: offer to import from the original app | planned |
| Unlock with password; wrong-password message | built |
| Account file damaged or cannot be opened: explain, offer to restore a backup | planned |

## 2. Main screen: account list

| Feature | Status |
|---|---|
| Row: alias, username, display name, session health, presence, last used, "unused for 20+ days" mark | built |
| Row: avatar picture | planned |
| Row: running state and current game | engine |
| Groups with collapse; show or hide groups | built |
| Search box; fuzzy search over accounts, games and actions | built / planned |
| Multi-select with Ctrl and Shift; actions on the whole selection | built |
| Drag and drop to reorder and to move between groups | built |
| Sort: my order, name, last used | built |
| Hide usernames (for streaming or screenshots) | built |
| Side panel: alias (50 characters), description (5000), group, custom name/value fields | built |
| Side panel: saved game or server, window position, FPS cap, process priority, auto-relaunch rules | engine |
| Remove accounts, with confirmation | built |

Session health: unknown, healthy, stale (not renewed for 30 days), expired,
restricted by Roblox. Expired needs a one-click "sign in again".

Presence: offline, online, in game, in Studio.

Right-click menu: launch, launch to..., Quick Log In, sign in again, open
browser, check session, sign out other sessions, account tools, move to group,
copy (username, user ID, profile link), remove. Copying the password or session
cookie needs an explicit warning and confirmation.

## 3. Adding accounts

| Feature | Status |
|---|---|
| Add with Quick Log In: large code, expiry countdown, "enter this on a signed-in device" | built |
| Its states: creating, waiting, code entered on the other device, finishing, done, expired, cancelled, failed | built |
| Add through a Roblox sign-in browser window | planned |
| Add by pasting a cookie: one / many at once, with a result per line | built / planned |
| Import from the original app: pick file, password if needed, preview with counts and problems, choose whether to take settings, summary. Says the original file is not changed | built |

## 4. Quick Log In: approve another device

A security-sensitive dialog. All of it is `built`.

1. Enter a 6-character code. The clipboard may pre-fill it but never submits it.
2. Permanent warning: never enter a code someone else gave you.
3. Look up, then show the device and location. Either may be "Roblox did not
   say".
4. Approve or Decline, every time. There is never a "remember this" option, and
   Approve must not be the visually careless default.
5. States: entering, looking up, confirm, approving, approved, declined. On error
   the dialog stays open with a message and next step for a new code.

## 5. Launching

| Feature | Status |
|---|---|
| Launch bar: game or place ID, optional server ID, private server link, or follow a user | engine |
| Launch the selected accounts | engine |
| Recent games and favourites as quick picks | engine |
| Queue panel, per account: queued, waiting (countdown, "rate limited"), signing in, starting, started, failed (message and next step), cancelled | engine |
| Queue controls: pause, resume, cancel one, cancel all, retry failed only | engine |
| Pick a random or the smallest server automatically | planned |

With multi-instance off, only one client can run at a time. Launching several
accounts is then refused and the UI must explain why and where to change it.

## 6. Dashboard: running clients

| Feature | Status |
|---|---|
| Row: account (or "unknown"), game, connection state, time in game, memory, CPU, last error | engine |
| States: starting, joining, in game, disconnected (with reason), at home screen, closed, crashed | engine |
| Close a client | engine |
| Focus or minimise its window; relaunch it now | planned |
| Auto-relaunch status: attempt 2 of 5, cooling down, quiet hours, gave up (with reason) | planned |
| Summary: running, disconnected, needs attention | planned |

## 7. Sessions

A session is a saved set of accounts, each with a game or server and a window
position, started together. All `planned`; saving them is in the engine.

- List of sessions with start button, account count and hotkey.
- Editor: name, hotkey, accounts, a target per account, a window position per
  account.
- Create one from what is running now.
- Progress while starting, with partial failure.

## 8. Window layouts

All `planned`; the positioning maths exists. Grid on one monitor, spread over all
monitors, or saved positions. Needs a small monitor preview, "arrange now", and
a hotkey to focus an account's window.

## 9. Games and servers

| Feature | Status |
|---|---|
| Search games: picture, name, creator, players; paging | planned |
| Favourites: add, rename, remove, including private servers | planned |
| Recent games | planned |
| Server list: players, maximum, ping, region; paging; join; copy server ID | planned |
| Private servers of a game: name, owner, players; join | planned |
| Find a player by username in a game's servers (slow, needs progress and cancel) | planned |
| All places of a game's universe | planned |

The web client behind these is written; no screen uses it yet.

## 10. Account tools

One account at a time. All `planned`; the web client behind them is written.

- Change password, change email, unlock the account PIN.
- Who can follow me into games: everyone, followers, following, friends, no one.
- Display name.
- Send a friend request; block, unblock and list blocked users.
- Outfits: list, preview and wear; then list items the account does not own.
- Open a browser window signed in as this account.
- If Roblox asks for a security check, say so and send the user to the browser
  window. The app never solves it.

## 11. Settings

| Page | Contents | Status |
|---|---|---|
| General | Hide usernames, groups, presence and its interval, unused-account days | built |
| General, more | Updates, start with Windows, minimise to tray, pictures, save passwords, renew sign-ins automatically, number of recent games, developer mode | planned |
| Launching | Delay between launches and its maximum, close the account's previous client, FPS cap (5-240), custom client settings file, server choice, start through a bootstrapper | engine |
| Multi-instance | On/off behind a risk notice, method (3 choices), protect the client's cookie file | built |
| Watcher | Close clients: at home screen, disconnected for N seconds, under N MB memory, wrong window title, over a maximum count; ignore clients already running; remember window positions | engine |
| Notifications | Windows toast, Discord webhook; on disconnect, on expired session | planned |
| Local API | On/off, port, access token (show, copy, regenerate), permissions, old-style routes, log of cookie access | partly built |
| Themes | Presets, five colours, live preview | built |
| Backups | List with date and size, restore with confirmation. Must say that older backups keep their old password | built |
| Password | Set, change or remove | built |
| About | Version, licence, credit and link to the original by ic3w0lf22 | planned |

**Risk notices** need one consistent, serious pattern: what it does, what can go
wrong, an explicit "I understand, turn it on". Used by multi-instance, cookie
file protection, the local API, and cookie access through the API.

## 12. Everywhere

| Feature | Status |
|---|---|
| Command palette (Ctrl+K): accounts, games, sessions, actions | planned |
| Notice area, not a pop-up: info, warning, error, each with a message and a next step | built |
| "Changes not saved" bar that stays until saving works, with "Save again" | built |
| Tray icon and menu: open, start a session, running count, exit | planned |
| Global hotkeys: start a session, focus an account | planned |
| Update available: version, changes, install or skip | planned |
| Empty states: no accounts, no search results, nothing running, no sessions, no favourites | partly built |
| Loading, offline and rate-limited states | partly built |

## Screens to draw, most important first

1. Main screen with the account list, side panel and launch bar
2. Dashboard with the launch queue
3. Quick Log In: approve, and add account
4. Sessions: list and editor
5. Games and server browser
6. Settings, including a risk notice
7. Command palette
8. First run, unlock and import
9. Account tools
10. Tray menu, notices, toasts and empty states

Useful to hand back: colours for both themes, type sizes, spacing, row heights,
corner radii, icons as SVG, and every control in normal, hover, focused,
disabled and busy states.

## Not in the app

Do not design these: captcha solving, creating accounts in bulk, script
executors, injection, or anything that changes the Roblox client.
