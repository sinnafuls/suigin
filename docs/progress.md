# Progress

Resume from here. Order of work: the brief's phases 0 to 3.

| Phase | State |
|---|---|
| 0 Recon | Done. `parity.md`, `legacy-formats.md`, `defects.md`, `roblox-api.md`, `platform.md` |
| 0.5 Contracts | Done. `ram-core` frozen; only the lead changes it |
| 1 Foundations | Done. `ram-app/src/main.rs` joins the real parts; the gate is `ram-app/tests/end_to_end.rs` (mock server, stub client) |
| 2 Features | Every branch is merged, up to `d2fbf0e`. The parity review found 27 features missing or partly done |
| 3 Adversarial review | In progress on `d2fbf0e`. Parity is done; security and chaos are running |

Gates for every merge: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`,
`cargo deny check`.

Nothing has been tested against live Roblox; `manual-tests.md` lists what must be. `master` is pushed to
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
- The damaged-file screen lists the backups and explains a manual restore, but
  cannot restore one itself. That needs an engine method that first moves the
  damaged file aside.
- A saved Discord webhook cannot be tested, only one being typed.
- Nothing reads the settings `auto_refresh_cookies` and `developer_mode`.
- Screens follow the owner's design (`ref/ui`, `ref/brand`, not in git).
- Releases need the owner's signing key (`releasing.md`). The release workflow
  has never run.
- A power cut between the two renames of a portable update leaves the program
  only as `.ram-old`. (`ram-update/src/portable.rs`)
