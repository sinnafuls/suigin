# Progress

Resume from here. Order of work: the brief's phases 0 to 3.

| Phase | State |
|---|---|
| 0 Recon | Done. `parity.md`, `legacy-formats.md`, `defects.md`, `roblox-api.md`, `platform.md` |
| 0.5 Contracts | Done. `ram-core` frozen; only the lead changes it |
| 1 Foundations | Done. `ram-app/src/main.rs` joins the real parts; the gate is `ram-app/tests/end_to_end.rs` (mock server, stub client) |
| 2 Features | In progress. Merged: engine methods, `ram-server`, `ram-cli`, `ram-update` with CI and packaging. In worktrees: `ram-browser`, UI foundation. Then the remaining screens and the app wiring |
| 3 Adversarial review | Not started |

Gates for every merge: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`,
`cargo deny check`.

Nothing has been tested against live Roblox. `master` is pushed to
https://github.com/sinnafuls/suigin after the gates pass.

## Open items

- FPS cap can stick: a client reportedly writes its settings back on close, so a
  capped client can overwrite the restored value. Needs a client-exited signal
  from the engine to the launcher. (`ram-launch/src/fps.rs`)
- Old account dates without an offset are imported as UTC, though the original
  wrote local time. (`ram-vault/src/legacy.rs`, `date`)
- `AccountControlData.json` and the `AccountControl` settings are not imported.
- Changing the vault password leaves older backups under the old password, and
  removed accounts stay in backups until rotated out. The UI must say so.
- `ram-app` does not use `ram-server`, `ram-update`, `ram-browser` or the
  engine's `Notifier` yet. `ram-update` also needs a skipped-version setting.
- Screens follow the owner's design (`ref/ui`, `ref/brand`, not in git). The
  foundation comes first, then the remaining screens in parallel.
- Releases need the owner's signing key (`releasing.md`). The release workflow
  has never run.
- A power cut between the two renames of a portable update leaves the program
  only as `.ram-old`. (`ram-update/src/portable.rs`)
