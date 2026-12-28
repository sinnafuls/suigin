# Contributing

## Build

You need Windows 10 or 11 (x64), [rustup](https://rustup.rs) and the Visual Studio C++ build tools. The toolchain
version comes from `rust-toolchain.toml`.

```powershell
cargo build --workspace
```

## Gates

CI runs these on every push and pull request. Run them before you open one;
[cargo-deny](https://github.com/EmbarkStudios/cargo-deny) is a separate install.

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

- No `unwrap`, `expect`, `panic!`, `todo!` or `unimplemented!` outside tests.
- `unsafe` only in a module named `win`, with a `SAFETY` comment on every block.
- New dependencies must be compatible with GPL-3.0.
- Do not weaken or skip a test to make it pass.

[docs/architecture.md](docs/architecture.md) explains the crates and the rules between them.
[docs/manual-tests.md](docs/manual-tests.md) lists what only a person can check against live Roblox.

## Never use real accounts

No real cookie, password, login code, token or account file goes into an issue, a pull request, a test, a fixture or
a screenshot. Tests talk to a mock server, use made-up accounts and never start or touch a real Roblox client. Read
a log file line by line before you share any of it. If you pasted a secret by mistake, deleting it is not enough:
sign out of all Roblox sessions and change the password.

## Out of scope

These will not be merged, in any form:

- solving or bypassing captchas, beyond the opt-in that exists: proof-of-work at launch and handing a captcha to a
  service the user configured, both off by default behind their own notices;
- guessing at challenge formats nobody has documented;
- creating accounts in bulk;
- injecting code into the client;
- reading or writing the client's memory;
- patching the client;
- a script executor, or anything that runs code in the client itself. Suigin may keep its own heartbeat and stats
  scripts, a loader the user opted into, and scripts sent over the remote channel with the user's permission, in the
  folders of a script host the user approved;
- anything that turns on remote control, the Windows service or a UAC change without the user doing it.

## Security problems

See [SECURITY.md](SECURITY.md). Do not open a public issue for them.

## Packaging and releases

[packaging/README.md](packaging/README.md) builds the zip and installer;
[docs/releasing.md](docs/releasing.md) is for maintainers.

## Licence

Contributions are under GPL-3.0-only, like the rest of the project. Suigin is a rebuild of
[Roblox Account Manager](https://github.com/ic3w0lf22/Roblox-Account-Manager) by ic3w0lf22.

Suigin is not made by, endorsed by or connected to Roblox.
