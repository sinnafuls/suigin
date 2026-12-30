<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/suigin-wordmark-dark.svg">
    <img src="assets/suigin-wordmark-light.svg" alt="Suigin" height="80">
  </picture>
</h1>

<p align="center">
  <strong>One player, many accounts.</strong><br>
  An open-source Roblox account manager for Windows, built in Rust.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-c8c8cc?style=flat&colorA=222222" alt="Windows 10 and 11">
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-DEA584?style=flat&colorA=222222&logo=rust&logoColor=white" alt="Rust"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-GPL--3.0-3FB950?style=flat&colorA=222222" alt="Licence: GPL-3.0"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#build">Build</a> ·
  <a href="#your-accounts">Your accounts</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="#contributing">Contributing</a>
</p>

---

Suigin keeps your Roblox accounts in one place, starts them in the games you choose, shows what is running, and
helps you fix what broke. It is a Rust rebuild of
[Roblox Account Manager](https://github.com/ic3w0lf22/Roblox-Account-Manager) by ic3w0lf22, which is now archived.

> [!NOTE]
> Launching, game tracking and the server list have been tried on live Roblox. Most other features have only been
> tested against a mock server. The [manual tests](docs/manual-tests.md) list what still needs checking there.

## Download

Get the setup or the portable zip from [Releases](https://github.com/sinnafuls/suigin/releases). It needs Windows 10
or 11 (x64). The programs have no code-signing certificate, so Windows may warn about an unknown publisher.

## At a glance

| | |
|---|---|
| **Accounts** | Groups, search, drag and drop, notes and custom fields, with session health and presence on every row. |
| **Quick Log In** | Approve another device, or add an account with a code. You always see the device and location first. |
| **Launching** | A queue that spaces out launches, backs off when Roblox limits you, and retries only what failed. |
| **Watching** | Reads process state and Roblox's own logs to tell joining from in game, disconnected or crashed, relaunches within limits you set, and can close or restart clients that hang, never join, fill the PC's memory or run out of time. An account can be left out. |
| **Schedules** | Work through lists of places, saved as JSON if you like, and hand over from one account of a group to the next after some hours. Off by default. |
| **Groups** | Launch a set of accounts together, each in its own game or on a shared pool of servers, with saved window positions and a hotkey, and replace one that a script reports as done. An account can be in several. |
| **Windows** | A grid with a fixed size or gaps, usernames in window titles, no minimise or maximise buttons, global hotkeys, and per-account CPU limits and mute. Off by default. |
| **Games** | Search games, browse servers, create a free private server, find a player and keep favourites. |
| **Script hosts** | For a script host you already use: Suigin's heartbeat and stats scripts in folders you approve, and goals that mark an account as finished. Running one is against Roblox's rules. Off by default. |
| **Scripts** | Keep your scripts in the app and give each one the accounts whose client runs it, from the approved script host's autoexec folder. Unverified on live Roblox. Off by default. |
| **Security checks** | A check at launch stops and asks you. You can opt in to answering proof-of-work puzzles, or to a solver you run or pay for. Unverified on live Roblox. Off by default. |
| **FPS unlocker** | Starts another maker's unlocker you point to while clients run. It may change Roblox's memory. Off by default. |
| **Error reports** | Copy a report without account data, or have warnings and errors sent to your own `https` address. Sending is off by default. |
| **Server regions** | Name where each listed server is, with an IP lookup service you choose. Off by default. |
| **Adding accounts** | Sign in on Roblox's page, use Quick Log In, paste cookies or `username:password` lines, or read them from a text file. You press Log in. |
| **Remote** | Optional commands from your own server, and a Windows service that starts and stops the app. A leaked server token can give access to your accounts. Unverified outside tests. Off by default. |
| **Proxies** | Send session checks through your own proxy list or a WebShare residential exit per account. Off by default. |
| **Protection** | Mark an account you care about, and nothing unattended closes, starts, renews or removes it. |
| **History** | What happened to each account and why, kept on this PC for 14 days. Clear it or turn it off. |
| **Export** | Move chosen accounts to another PC in a file encrypted with a password. |
| **Privacy** | Clean accounts out of two of Roblox's local files when no client is open, and choose whether browser profiles are kept. Unverified on live Roblox. Off by default. |
| **Local API** | Control the app from other programs on your PC, or with the `suigin` command. An AI assistant can use it through `suigin mcp`. Off by default. |
| **Import** | Brings over accounts from Roblox Account Manager and never changes the original file. |

**Not here yet**, compared with the original: browser proxies.

## Your accounts

- **Encrypted on your PC**, with your Windows sign-in or a password you choose.
- **Hard to lose.** Every save is atomic, and earlier versions are kept as backups you can restore.
- **Kept out of logs.** Cookies, passwords and login codes are never written to logs or error messages.

Never enter a Quick Log In code that someone else gave you. It signs them in to your account.

### Several clients at once

This is off by default. Suigin holds a named Windows object in its own process and does not touch the Roblox client.
A 2025 DevForum post calls running several clients an exploit, though not one Roblox bans for, and says that can
change. We have not confirmed that its author is Roblox staff, or that this works on current Roblox builds. The evidence
is in [platform notes](docs/platform.md).

### What it will not do

Create accounts in bulk, inject code, or change the Roblox client. With the privacy cleanup on, it edits two files where
the client keeps account data, and nothing else of Roblox's beyond the frame rate cap you set. It connects to no command server and installs no
service unless you set that up yourself. Suigin ships no script host; it only keeps files
in the folders of one you approve. It solves no captcha itself: if you turn that on, it asks a third-party service
you choose, **which receives the account's full cookie**. Answering Roblox's checks can get accounts restricted, and
none of it has been confirmed to work on live Roblox.

## Build

You need Windows 10 or 11 (x64), [Rust](https://rustup.rs) 1.95 or later, and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/sinnafuls/suigin.git
cd suigin
cargo build --release --workspace
.\target\release\suigin-app.exe
```

To look around without real accounts, run the demo on fake data:

```powershell
cargo run --release -p ram-app --example demo
```

## Documentation

| Page | What is in it |
|---|---|
| [Command line](docs/cli.md) | The `suigin` command |
| [Local API](docs/local-api.md) | Endpoints, permissions and the token |
| [Remote](docs/remote.md) | The command channel, the Windows service and their risks |
| [Manual tests](docs/manual-tests.md) | What still needs checking against live Roblox |
| [Architecture](docs/architecture.md) | The crates, and the rules between them |
| [Roblox API](docs/roblox-api.md) | Every endpoint used, marked confirmed, assumed or dead |
| [Platform notes](docs/platform.md) | Launch protocol, client logs and multi-instance |
| [Old file formats](docs/legacy-formats.md) | How `AccountData.json` is read |

## Contributing

Bug reports and pull requests are welcome in
[issues](https://github.com/sinnafuls/suigin/issues) and [pull requests](https://github.com/sinnafuls/suigin/pulls).
**Never paste a cookie, a password or your account file.** Tests use a mock server and made-up accounts, so you never
need a real one. Before you open a pull request, run:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

## Licence

[GPL-3.0](LICENSE), like the project it is based on. Thanks to
[ic3w0lf22](https://github.com/ic3w0lf22) and everyone who worked on the original.

Suigin is not made by, endorsed by or connected to Roblox.
