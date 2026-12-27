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
| `ram-engine` | `Engine`, the only object front ends talk to |
| `ram-server` | `start(Arc<Engine>, Options) -> Result<Handle, StartError>`, see `local-api.md` |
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
- Dependencies used by one crate go in that crate's `Cargo.toml`. The root
  manifest and `ram-core` are changed only by the lead.
- Quick Log In approval takes `PendingApproval` by value, so it cannot be stored
  or replayed (defect 0). Declining sends nothing: there is no evidence that an
  approving session may call `cancel`.

## Data

`%LOCALAPPDATA%\suigin\` holds `vault.ram`, `backups\`, `logs\` and
`browser\<account id>\`. Files of the original app are only ever read.
