# Progress

Resume from here. Order of work: the brief's phases 0 to 3.

| Phase | State |
|---|---|
| 0 Recon | Done. `parity.md`, `legacy-formats.md`, `defects.md`, `roblox-api.md`, `platform.md` |
| 0.5 Contracts | Done. `ram-core` frozen; only the lead changes it |
| 1 Foundations | In progress. Merged: `ram-engine` (accounts, import, health, Quick Log In), `ram-launch`. In worktrees: vault, api, watch, UI shell |
| 2 Features | Not started |
| 3 Adversarial review | Not started |

Gates for every merge: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`,
`cargo deny check`.

Nothing has been tested against live Roblox. Nothing has been pushed.

## Open items

- FPS cap can stick: a client reportedly writes its settings back on close, so a
  capped client can overwrite the restored value. Needs a client-exited signal
  from the engine to the launcher. (`ram-launch/src/fps.rs`)
- `LaunchQueue` limits a server's `Retry-After` to `max_delay`, so it can retry
  sooner than Roblox asked. (`ram-launch/src/queue.rs`, `State::pace`)
- `ram-engine` does not launch, watch or relaunch yet.
