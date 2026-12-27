# Decisions

Newest last. Each entry says who decided and why.

## D1. Local git repository, no remote (lead, 2026-12-27)

`git init` on `main`, with local commits and one worktree per writing agent, as
the brief requires. Nothing is pushed without the owner's approval. `ref/` holds
the original source, is read-only and is git-ignored.

## D2. Multi-instance is built, opt-in (owner, 2026-12-27)

The owner chose this after seeing the evidence in `docs/platform.md` section 1.

- Off by default.
- Hold the named object from our own process only. Never close handles inside
  Roblox, patch the client, inject code or read its memory.
- If Roblox (including its tray process) already holds the name, tell the user
  to close it. Do not kill it or take it over.
- Turning it on shows a risk notice that quotes the DevForum posts of
  2025-07-30: "Multi-instance is considered an exploit, but we don't ban for it
  (this doesn't mean that won't change in the future)." The notice says we have
  not confirmed that the poster is Roblox staff.
- `UNVERIFIED LIVE` until the owner reports the manual test. Sources disagree on
  whether it works on current builds. If it fails, it is marked unsupported.

- Working tools disagree on which name to hold (mutex only, event only, or
  both), so the choice is a setting with three values. The app records, per
  Roblox build, whether two clients stayed up. Default: event name only, until
  the manual test says otherwise.
- The error 773 workaround (keeping `RobloxCookies.dat` open so clients cannot
  overwrite it) is a separate option, off by default. We never read, move or
  edit that file.
- The two multi-instance repos in `ref/` have no licence file: facts only, no
  copied code.

## D3. Old FPS flag is not ported (lead, 2026-12-27)

`DFIntTaskSchedulerTargetFps` is reported dead by RoALT, a third-party source.
The FPS cap uses `FramerateCap` in `GlobalBasicSettings_13.xml`. All clients
share that file, so launches with different caps must be serialised.

## D4. Further features not ported (lead, 2026-12-27)

Proposed by the recon pass, on top of the brief's exclusions. Easy to reverse.

- V15 account dump: writes cookies and passwords in clear text.
- J10 "old join method": never worked in the repo source (defect 9). Direct
  start of the client replaces it.
- B05 Chromium/CefSharp choice: WebView2 replaces both.
- P10 help, Discord and donate links: they belong to the original project. The
  README and About page credit and link it instead.

## D5. Legacy import details (lead, 2026-12-27)

- Password files use Argon2i v1.3 (t=6, m=128 MiB, p=1) over SHA-512 of the
  UTF-8 password. The new vault uses Argon2id; the two must not share code paths.
- 3.7.2 may store data outside its exe folder, so import always offers a file
  picker as well as the known locations.
- Remembered `Prompts` answers are never imported.

## D6. Extra crate `ram-engine` (lead, 2026-12-27)

The brief lists nine crates. The GUI, CLI and local API all need the same
orchestration (launch queue wiring, sessions, health checks, saving rotated
cookies). Putting that in `ram-app` would make the CLI depend on the GUI, so it
lives in `ram-engine`, owned by the lead.

## D7. Contract changes after the freeze (lead, 2026-12-27)

- `AuthApi::validate` returns `NewLogin` instead of `User`. Roblox can replace
  the cookie during the check, and the old signature lost the new one.
- A resolved share link has `access_code: Some("")`, meaning "join by link code".
- `LaunchQueue` waits as long as `Retry-After` asks, up to 24 hours, even past
  `max_delay`. The first version cut it to `max_delay`, and its test expected
  that; the expectation was changed with the behaviour.
- `ClientLauncher::configure` passes changed settings to the launcher.

## D8. Launching without multi-instance (lead, 2026-12-27)

With multi-instance off, Roblox closes the running client when another starts.
So the engine refuses to queue several accounts at once, treats that exit as
expected, and does not relaunch an account while another account's client runs.

## D9. Updater in its own crate `ram-update` (lead, 2026-12-27)

The brief puts the updater in `ram-app`. A separate crate lets it be built and
attacked in tests without the GUI. The release repository and the public signing
key are build-time values. A build without them has updates switched off, because
no repository or key exists yet and only the owner can create them.

## D10. The app is called Suigin (owner, 2026-12-27)

Name, logo and wording follow the owner's brand sheet. What the lead decided on
top of it:

- The command-line tool is `suigin.exe`, as the brand sheet asks, instead of the
  brief's `ram`. The window is `suigin-app.exe`, because Windows file names
  ignore case and both cannot be `suigin.exe`. Shortcuts say "Suigin".
- Data lives in `%LOCALAPPDATA%\suigin`. Nothing was released under the old
  folder name, so there is no migration.
- The crates keep their `ram-` prefix. It is internal, and the brief names them.
- Strings of the original's file formats still say "Roblox Account Manager":
  they are needed to read its files.

## D11. More contract changes (lead, 2026-12-27)

- `UsersApi::picture_urls` and `picture` replace `GamesApi::icon_url`. Pictures
  come from `*.rbxcdn.com` without a cookie, https only, at most 2 MB.
- `Event::Relaunch` and `Engine::relaunches` tell the dashboard why a lost client
  is not back yet.

## D12. Public repository (owner, 2026-12-27)

The owner supplied https://github.com/sinnafuls/suigin, which replaces the
"no remote" part of D1. The lead pushes `master` (the owner's choice of branch name) after the gates pass. Agent
branches stay local. Tags, releases, repository settings and secrets still need
the owner's approval.

## D13. Packaging and update signing (release agent, 2026-12-27)

Inno Setup builds a per-user installer that needs no administrator rights and
never deletes the data folder. Updates are signed with minisign; the signed
manifest binds product, version, file names, sizes and hashes. Release workflows
run only on a version tag and make a draft. Steps are in `releasing.md`.

## D14. Contract changes for the screens (lead, 2026-12-27)

- `LaunchError::NeedsMultiInstance` replaces a generic `Unsupported`, so front
  ends can offer the setting instead of guessing the cause.
- `General::skipped_version` holds the update the user chose to skip.
