# Progress

Resume from here. Order of work: the brief's phases 0 to 3.

| Phase | State |
|---|---|
| 0 Recon | Done. `parity.md`, `legacy-formats.md`, `defects.md`, `roblox-api.md`, `platform.md` |
| 0.5 Contracts | Done. `ram-core` frozen; only the lead changes it |
| 1 Foundations | Done. `ram-app/src/main.rs` joins the real parts; the gate is `ram-app/tests/end_to_end.rs` (mock server, stub client) |
| 2 Features | In progress. In worktrees: `ram-browser`, `ram-update` with CI and packaging. Lead: engine methods. Then `ram-server`, `ram-cli`, plain UI screens |
| 3 Adversarial review | Not started |

Gates for every merge: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`,
`cargo deny check`.

Nothing has been tested against live Roblox. Nothing has been pushed.

## Open items

- FPS cap can stick: a client reportedly writes its settings back on close, so a
  capped client can overwrite the restored value. Needs a client-exited signal
  from the engine to the launcher. (`ram-launch/src/fps.rs`)
- Old account dates without an offset are imported as UTC, though the original
  wrote local time. (`ram-vault/src/legacy.rs`, `date`)
- `AccountControlData.json` and the `AccountControl` settings are not imported.
- Changing the vault password leaves older backups under the old password, and
  removed accounts stay in backups until rotated out. The UI must say so.
- `ram-engine` launches, watches, closes by rule and relaunches
  (`Engine::with_clients`). Not wired yet: window layouts, remembered window
  positions, starting a saved session, server shuffle, notifications.
- UI design comes from a separate design agent, working from `ui-features.md`.
  Until it arrives, keep screens plain and functional; do not polish them.
- UI needs from the engine: one atomic bulk edit plus reorder (moving N accounts
  now saves N times), and setters for the API token and Discord webhook.
