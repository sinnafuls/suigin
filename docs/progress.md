# Progress

Resume from here. Order of work: the brief's phases 0 to 3.

| Phase | State |
|---|---|
| 0 Recon | Done. `parity.md`, `legacy-formats.md`, `defects.md`, `roblox-api.md`, `platform.md` |
| 0.5 Contracts | Done. `ram-core` frozen; only the lead changes it |
| 1 Foundations | In progress: vault, api, launch, watch in worktrees; lead writes `ram-engine`; UI follows |
| 2 Features | Not started |
| 3 Adversarial review | Not started |

Gates for every merge: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`,
`cargo deny check`.

Nothing has been tested against live Roblox. Nothing has been pushed.
