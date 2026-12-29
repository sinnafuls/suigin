# Platform facts: Roblox on Windows 10/11 x64

Compiled 2026-12-27. Research only; Roblox was not launched.

Status: `confirmed` = read directly in the named source (for third-party code,
this confirms what that code does or says, not Roblox's own documentation).
`assumed` = inferred or not verified. `dead` = do not use.

Sources:
- [R] RoALT 1.8.6, 2026-12-20, third party, github.com/inspectsoftware/RoALT.
  Paths are relative to that repository.
- [W] RoALT `docs/research/fixtures/authlaunch-web-launch-uri-spec.json`:
  derived from Roblox's GameLaunch.js as served 2026-10-24. Secondary.
- [L] RoALT `docs/research/fixtures/multiinstance-log-line-samples.json`:
  redacted lines from clients 0.730-0.743, Jul-Oct 2026. Secondary.
- [C] Original C# source, `ref/Roblox-Account-Manager/RBX Alt Manager`.
- [P] Folder listing of this PC, 2026-12-27.

## 1. Multi-instance

Verdict: UNCLEAR on current builds, and against Roblox's stated wishes.
Not tested here. The lead checked the sources below on 2026-12-27.

Works, according to:
- RoALT 1.8.6 (2026-12-20) ships it, holding `ROBLOX_singletonEvent`.
- ROROROblox issue 309 (2026-11-30, client 0.748) records two game clients
  running together while a third launch crashed in Roblox's
  `SingleInstanceGuard` after the tray process had been killed.
  https://github.com/estevanhernandez-stack-ed/ROROROblox/issues/309

Does not work, according to:
- JeskoMts/Instance-Manager `docs/VERIFICATION.md`, release 1.1.5 (2026-11-09,
  client 0.746): holding both names makes a second client exit. That tool then
  moved to closing handles inside Roblox, which this project will not do.
- ethanstoner/Roblox-Account-Manager issue 7 (2026-09-23): the original's
  `ROBLOX_singletonMutex` alone is no longer enough.
- Fishstrap has discontinued the feature (issues 1235, 1309, 1353; May-Jun 2026)
  and says Roblox is actively adding measures against it.

Owner-supplied references in `ref/` (source read by the lead, not run). Neither
has a licence file, so use them for facts only and copy no code:
- MultipleRobloxInstances (Avaluate, commit 022d373, 2026-11-29) holds only
  `ROBLOX_singletonMutex` (`MainWindow.xaml.cs:500-503`). Its README says it is
  "working as of November 2026". For error 773 it keeps `RobloxCookies.dat` open
  with no sharing (`:516`). It asks to close running clients first. This
  contradicts the report above that the mutex alone is not enough.
- MultiRoblox (HyperlinksSpace, commit cff79b6, 2026-08-19) holds both names as
  mutexes (`MultiRobloxController.cs:585-587`) and refuses to launch if
  `ROBLOX_singletonEvent` already exists as an event (`:623-642`).
  `test-coexist-guard.ps1` checks that two clients stay open; no recorded result
  is in the repo. It starts clients with `-app`, not a join URI, and moves
  `RobloxCookies.dat` aside, which this project will not do.

The tools disagree on which names to hold, so test each choice per build.

Policy: DevForum topic 3829253, posts 13 and 15, Bitdancer, 2025-07-30:
"Multi-instance is considered an exploit, but we don't ban for it (this doesn't
mean that won't change in the future)." and "It explicitly bypasses code in the
engine that was written to prevent multiple instances." Fishstrap's maintainers
treat this as a Roblox staff statement. The forum data fetched here does not
label the poster as staff, so that is unconfirmed.

Tray process: Roblox may leave `RobloxPlayerBeta.exe --launch-to-tray` running.
It can hold the names before we start, and killing it while other clients run
can break the next launch (ROROROblox issue 309).

Details from RoALT:

- confirmed: RoALT's stated mechanism is that a new client creates the event
  `ROBLOX_singletonEvent` and closes the running client. Holding a mutex with
  exactly that name first makes the event creation fail.
  [R src-tauri/src/instances/multi.rs]
- confirmed: it must be held before any Roblox process starts, including the
  tray copy; otherwise RoALT reports Roblox as already running. [R multi.rs]
- confirmed: Roblox can leave an idle copy (`--launch-to-tray`) that takes over
  the next launch. [R CHANGELOG 1.4.0, 2026-11-25; process.rs]
- confirmed: RoALT records per build whether multi-instance worked and warns
  when a build closes a client as another starts.
  [R CHANGELOG 1.6.0, 2026-12-07]
- confirmed: client logs show a wait on a mutex and a separate event signal
  under `FLog::WndProcessCheck`. The object names are not logged. [L]
- assumed: the original's `ROBLOX_singletonMutex` alone is not enough now.
- Unsupported: RoALT's "take over" closes handles inside Roblox. Do not copy
  it. Ask the user to close Roblox instead.

Error 773:
- confirmed: RoALT describes 773 as another client changing this client's
  sign-in during a teleport. [R src-tauri/src/instances/reasons.rs]
- confirmed: RoALT's mitigation holds exclusive locks on
  `%LOCALAPPDATA%\Roblox\LocalStorage\RobloxCookies.dat` and `appStorage.json`.
  [R multi.rs] Side effects are unknown; do not enable by default untested.
- unconfirmed: a separate same-IP limit.

Store/UWP build:
- confirmed: RoALT excludes `WindowsApps` paths and says that build can't be
  started with a launch URI. [R src-tauri/src/launcher/client.rs]
- unconfirmed: its multi-instance behaviour.

Do not tell users it is safe.

Settling test (clean PC or VM, stock website install, two throwaway accounts):
1. Exit Roblox and its tray copy. Check no `RobloxPlayerBeta.exe` remains.
2. Record the version folder name.
3. In our process call `CreateMutexW(NULL, FALSE, "ROBLOX_singletonEvent")`.
   Require a valid handle; keep it open.
4. Launch account A into a public place; wait for `! Joining game`.
5. Launch account B the same way.
6. Pass: both PIDs stay alive and in game for 30 minutes.
7. Teleport each client once; record any 773.
8. Repeat with only `ROBLOX_singletonMutex`, with both names, and with neither.
   The "neither" run must fail, or the test proves nothing.
9. Repeat after each Roblox update.

## 2. Launch protocol

Format, confirmed in [W] and [R src-tauri/src/launcher/uri.rs]:

    roblox-player:1+launchmode:play+gameinfo:<TICKET>+launchtime:<UNIX_MS>
    +placelauncherurl:<ENCODED_URL>+browsertrackerid:<BTID>
    +robloxLocale:en_us+gameLocale:en_us+LaunchExp:InApp

(One line in use.)

| Field | Meaning |
|---|---|
| launchmode | `play` |
| gameinfo | auth ticket, percent-encoded |
| launchtime | Unix time in ms |
| placelauncherurl | full URL, percent-encoded |
| browsertrackerid | numeric ID; same value as inside the URL |
| robloxLocale, gameLocale | for example `en_us` |
| channel | website omits it on Windows; RoALT sends `channel:` empty to force production |
| LaunchExp | `InApp`; `PreferInApp` is the website's other value |

Base URL: `https://www.roblox.com/Game/PlaceLauncher.ashx`
Query starts `request=<TYPE>&browserTrackerId=<BTID>`.

| Type | Parameters |
|---|---|
| RequestGame | placeId, launchData?, isPlayTogetherGame=false |
| RequestGameJob | placeId, gameId=<job UUID>, isPlayTogetherGame=false |
| RequestPrivateGame | placeId, accessCode or linkCode |
| RequestFollowUser | userId |
| RequestPlayTogetherGame | placeId, conversationId |

All end with joinAttemptId (UUID) and joinAttemptOrigin (`PlayButton`,
`JoinInstance`, `JoinUser`); both are optional for RequestPlayTogetherGame. [W]

Encoding: encode query values, with spaces as `+`, then percent-encode the
whole URL again. launchData limit: 200 bytes. [R uri.rs, launcher/mod.rs]

Ticket, confirmed as the website flow in [W]:
1. GET `https://auth.roblox.com/v1/client-assertion/`
2. POST `https://auth.roblox.com/v1/authentication-ticket/` with that JSON, or
   `{}` if step 1 failed.
3. Read header `rbx-authentication-ticket`.
RoALT 1.8.6 still launches with it, so the ticket is still in use. Fetch it
just before launch and never log it or the full URI.

Deeplinks, which "Copy launch link" makes:

    roblox://placeId=<PLACE>
    roblox://placeId=<PLACE>&gameInstanceId=<job UUID>
    roblox://placeId=<PLACE>&linkCode=<CODE>      (and/or accessCode=<CODE>)

The form and the parameter names are in Roblox's
[deep link page](https://create.roblox.com/docs/production/promotion/deeplinks)
(read 2026-12-28). assumed: the Windows client acts on them as written there
(manual test 18). assumed: they carry no ticket, so they can't select
an account. Do not use them for account launches.

Finding the client:
- confirmed: versions are in `%LOCALAPPDATA%\Roblox\Versions\version-<hash>\`
  and contain `RobloxPlayerBeta.exe`. [P]
- confirmed: neither folder here has `RobloxPlayerLauncher.exe`, which the C#
  patcher requires, so that check would fail here. [P; C ClientSettingsPatcher.cs]
- confirmed as RoALT's lookup [R client.rs]: `clientExe` and `version` under
  `Software\ROBLOX Corporation\Environments\roblox-player` (HKCU, then HKLM);
  handler at `Software\Classes\roblox-player\shell\open\command`; then newest
  version folder. Registry entries can name deleted folders: check the file.
- confirmed: RoALT also searches `%LOCALAPPDATA%\{Bloxstrap, Fishstrap,
  Froststrap,Voidstrap}\Versions`. If the handler is not a Roblox exe, treat it
  as a bootstrapper. [R client.rs]
- confirmed: on this PC the HKCU handler runs `RobloxPlayerBeta.exe` in the
  version folder directly with `%1`. The `Environments\roblox-player` key is
  absent, so the lookup must fall through to the handler. [checked 2026-12-27]

Recommendation: start `RobloxPlayerBeta.exe` directly with the URI. Offer
"launch through my bootstrapper" as an option.

## 3. Processes

- confirmed: client `RobloxPlayerBeta.exe`; crash handler
  `RobloxCrashHandler.exe`. [P] Installer `RobloxPlayerInstaller.exe`.
  [R process.rs]
- confirmed: with direct start RoALT treats the spawned PID as the client. A
  bootstrapper exits by design, so its PID is not the client. [R launcher/mod.rs]
- Mapping: use a unique BTID per launch. Direct start: store PID plus process
  start time. Bootstrapper: find the log containing that BTID, then match by
  start time (assumed to be reliable; test it).
- unconfirmed: BTID in the client's command line after a handoff.
- confirmed: RoALT uses short-lived, limited handles because, it says,
  long-held full handles have been flagged by anti-cheat. [R process.rs]
  Use PROCESS_QUERY_LIMITED_INFORMATION; never request VM rights.
- Suspend after launch calls `NtSuspendProcess` and `NtResumeProcess` (ntdll, not
  in the SDK headers) on a handle with `PROCESS_SUSPEND_RESUME`; a stub process
  stops and resumes. unconfirmed: that a live client survives it, and that the
  right is granted on it. Nothing reads or writes its memory.
- unconfirmed: window class and title. Pick the visible, unowned, captioned,
  largest top-level window of the PID, as RoALT does. [R process.rs]
- Titles are set with `WM_SETTEXT` through `SendMessageTimeoutW` and
  `SMTO_ABORTIFHUNG`, so a hung window cannot hold up the scan (tested on a stub
  process). unconfirmed: that Roblox keeps a title set from outside.
- The minimise and maximise buttons are removed by clearing `WS_MINIMIZEBOX` and
  `WS_MAXIMIZEBOX` on a captioned window that answers. unconfirmed: that Roblox
  keeps them off, above all through full screen.
- CPU limits are `SetProcessDefaultCpuSets`, which needs only
  `PROCESS_SET_LIMITED_INFORMATION`: a preference the scheduler follows, not a
  hard cap like affinity. unconfirmed: that a running client accepts it.
- Mute is `ISimpleAudioVolume` on the sessions of the client's PID, on every
  active playback device, never the endpoint volume. Windows remembers it per
  program, so Suigin notes what it muted (`muted-apps` in its data folder) and
  unmutes a later client once mute is off. unconfirmed: that the session
  belongs to the client's own PID on live Roblox.

## 4. Logs

Directory: `%LOCALAPPDATA%\Roblox\logs`.
Name: `<version>_<UTC yyyymmddThhmmssZ>_Player_<HEX>_last.log`. [L]
Crash-handler logs end `_CrashHandler_last.log`. The C# filename regex matches
those too, because `\w+` includes `_`; exclude them. [C RobloxProcess.cs; L]

Line: `<UTC>,<seconds>,<thread hex>,<digit>[,<Severity>] [<channel>] message`.
The C# timestamp regex does not allow the severity field. Make it optional:

    ^\S+Z,[\d.]+,[0-9a-f]+,\d+(?:,\w+)?\s+

Log to launch: `[FLog::LogWin32BTId] ... websiteBTId is <BTID>`. [L]
assumed: the `<HEX>` in the name is not the PID.

| Event | Text after the prefix (invented values) | C# pattern |
|---|---|---|
| Joining | `[FLog::Output] ! Joining game '00000000-0000-4000-8000-000000000000' place 1234 at 192.0.2.1` | holds |
| Join details | `[FLog::GameJoinLoadTime] Report game_join_loadtime: placeid:1234, join_time:0.5, universeid:5678, ...` | new |
| Joined | `[FLog::Network] Replicator created: <PTR>` | new |
| Disconnected | `[FLog::Network] Time to disconnect replication data: 0.1` | new |
| Reason | `Disconnected from server for reason: Player: 285 (DisconnectClientInitiated)` | new |
| Reason | `Connection closed by server for reason: RCC: 288 (DisconnectServerShutdown)` | new |
| Reason | `[FLog::Network] Disconnection Notification. Reason: 267` | new |
| Reason text | `[FLog::Network] Lost connection with reason : <text>` | new |
| Leaving game | `[FLog::SingleSurfaceApp] leaveUGCGameInternal` | new |
| Closing | `[FLog::SingleSurfaceApp] shutDown: (stage:UGCGame).` | new |

Rows above: confirmed in [L]. "Replicator created" as the joined signal is my
reading. The join-details line contains a user ID: don't store it raw.

C# patterns not present in [L], so unconfirmed (absence is not proof):
- `Sending disconnect with reason: N`
- `returnToLuaApp: ...` (both forms)
- `UGCGameController` and `SurfaceController` DataModel lines

Teleport: no specific line found. assumed: a new `! Joining game` in the same
log without a process exit.
Crash: no log line found. Treat process exit without `shutDown` as a probable
crash, supported by a crash-handler log.

Reason codes as RoALT reads them [R reasons.rs]: 17/279 failed to connect;
260/261/262/266/277 connection lost; 264/273 signed in elsewhere; 267 kicked;
268 unexpected client behaviour; 271/274/288 server shut down; 275 maintenance;
278 idle; 280 outdated client; 285 left; 524 not allowed; 529 service problem;
600 banned from experience; 610 couldn't join; 769-773 teleport failed.

Keep patterns in a data file so they can be updated without a release.

## 5. Client settings

FastFlags:
- confirmed: path the C# uses is
  `<version folder>\ClientSettings\ClientAppSettings.json`. [C]
- confirmed: RoALT states Roblox honours only allowlisted flags, citing the
  DevForum post "Allowlist for local client configuration via Fast Flags".
  [R src-tauri/src/launcher/flags.rs]
- dead (per RoALT): `DFIntTaskSchedulerTargetFps`. It states the allowlist
  refuses every frame-rate flag. [R launcher/client_settings.rs]
- unconfirmed: the exact allowlist. Re-read
  https://devforum.roblox.com/t/allowlist-for-local-client-configuration-via-fast-flags/3966569
  before shipping any flag UI. RoALT currently offers MSAA, texture quality,
  CSG distances, renderer choice, gray sky, grass distance, FRM level and
  voxelizer pause.

FPS cap:
- confirmed: `%LOCALAPPDATA%\Roblox\GlobalBasicSettings_13.xml` exists. [P]
- confirmed: RoALT writes `<int name="FramerateCap">N</int>` there. It says each
  client reads the file once at start and writes all settings back at close.
  [R client_settings.rs]
- Result: the file is shared; different caps need serialised launches.
- Procedure: lock launches; save the user's value and the cap in a journal;
  write atomically; launch; wait until read; restore; unlock. When no client
  runs any more, restore again if the file holds a cap of ours, and delete the
  journal.
- confirmed: RoALT uses these as signs that the file was read (measured on
  0.745): `SceneManager: resizing main targets` or `Replicator created`.
- unconfirmed: the maximum. RoALT accepts 5-360, but a DevForum thread is titled
  as saying Roblox caps at 240 regardless:
  https://devforum.roblox.com/t/roblox-caps-fps-at-240-regardless-of-globalbasicsettings13xml-framerate-cap/4451048
  Offer up to 240 until tested.

Priority: confirmed that RoALT 1.8.6 applies lower CPU priority and Windows
Efficiency mode, and leaves the first load unthrottled because CPU caps stalled
it. [R CHANGELOG 1.8.5, 1.8.6] No Roblox statement on this was confirmed.

## 6. WebView2

- confirmed: RoALT (Tauri 2.12, `webview2-com` 0.39) uses
  `ICoreWebView2CookieManager` and a separate data directory per account.
  [R src-tauri/Cargo.toml, src/webview.rs]
- confirmed: it says a fresh profile per sign-in drew Roblox's captcha (403) on
  most sign-ins, so profiles are kept. [R webview.rs]
- confirmed: it opens `about:blank`, sets up the webview, then navigates to the
  login page, and polls for the cookie. [R webview.rs]
- confirmed: it allows only Roblox, Google and Apple sign-in pages.
  [R CHANGELOG 1.3.0, 2026-11-20]
- confirmed: it clears `WEBVIEW2_*` environment variables at start, because
  they override the app's options. [R webview.rs]
- unconfirmed: which wry version exposes HttpOnly cookies and cookie setting.
  Check https://docs.rs/wry/latest/wry/struct.WebView.html when pinning it.

Recommended design (judgement):
- Separate helper exe with its own event loop, not a child of the egui window.
  This avoids sharing eframe's loop, and a WebView2 crash can't take down the UI.
- One persistent folder per account; never open it from two processes with
  different options.
- To browse as an account: open `about:blank`, set `.ROBLOSECURITY` (domain
  `.roblox.com`, path `/`, Secure, HttpOnly), then navigate.
- After login read cookies for `https://www.roblox.com/`. Return the value over
  a private pipe, never through arguments, files or logs.
- Runtime detection: assumed, call
  `GetAvailableCoreWebView2BrowserVersionString`; on failure link to Microsoft's
  installer.

Captchas (2026-12-28): the app solves none in a web view. A check it cannot answer is completed by the user in the
account's browser window, which opens on `https://www.roblox.com/home` with the account's cookie; that Roblox shows
the check there is assumed. No WebView2 debug port is opened.

## 7. Open questions, in order

1. Section 1 test on the current build.
2. Whether Roblox has changed its position since the July 2025 posts.
3. Old disconnect and return-to-app log lines on the current client.
4. FPS caps above 240.
5. FastFlag allowlist contents.
6. wry cookie API version; login captcha rate in our helper.
7. Window class and title; deeplink format; Store build behaviour.

**Staying awake:** Windows documents `SetThreadExecutionState` as lasting until the calling thread ends or clears it. It
does not stop sleep the user starts, closing the lid, or a low battery.

## 8. Script hosts

None of this is confirmed on a current host. The folder names and programs are what the original tool looked for.

| Host | Folders looked for | Program |
|---|---|---|
| Volt | `autoexec` or `autoexecute`, `workspace` | `tauri-app.exe` |
| Seliware | also `seliware-autoexec`, `seliware-workspace` | `app.exe` |
| Wave, Potassium | `autoexec` or `autoexecute`, `workspace` | none known |

- The roots `%LOCALAPPDATA%\Wave` and `\Potassium` are inferred from the names. Folders are searched three levels deep.
- Assumed: a host offers `writefile`, relative to its workspace. Nothing shows that it can rename a file, so the
  scripts write in place and Suigin skips a half-written file.
- The original warns that Potassium on Windows 11 wants its tool on `C:\`. Untested.

## 9. The Windows service

Assumed from Microsoft's documentation and not tried on a real install: a LocalSystem service gets the console user's
token with `WTSQueryUserToken` for `WTSGetActiveConsoleSessionId`, and `CreateProcessAsUser` with `winsta0\default` and
that user's environment block shows the program on the user's desktop. For an administrator with UAC on, that token is
the filtered one. A window message from a process started this way reaches the running app.

## 10. Account data in the client's local files

Both files are in `%LOCALAPPDATA%\Roblox\LocalStorage`. Roblox does not document them.

- assumed: `RobloxCookies.dat` holds the client's sign-in, and a client that finds it empty makes a new one.
- assumed: `appStorage.json` is one JSON object. Entries such as `Username`, `UserId` and `PreviousAccountsList`, and keys
  that contain a user ID, are about accounts; some values are JSON documents kept as text.
- assumed: the client makes new values for `AppInstallationId`, `BrowserTrackerId`, `WinInstallerDiceRoll` and
  `WinPreExpDiceRoll` when they are missing. The `BrowserTrackerId` in a launch address is Suigin's own and separate.
- assumed: the tray process can write these files when it ends, so they are not cleaned beside it.

None of this has been tried live. Tests 89 to 93 in [manual tests](manual-tests.md) settle it.
