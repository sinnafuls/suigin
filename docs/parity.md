# Feature parity

Locations are relative to `ref/Roblox-Account-Manager/RBX Alt Manager/`. Abbreviations: `AM` = `AccountManager.cs`, `Acc` = `Classes/Account.cs`, `SL` = `Forms/ServerList.cs`, `SF` = `Forms/SettingsForm.cs`, `AU` = `Forms/AccountUtils.cs`, `AC` = `Nexus/AccountControl.cs`.

Status is `planned` or `dropped (reason)`. Test names what must be proved; HTTP tests run against a mock server, never real accounts. Known defects (`defects.md`) are not to be reproduced.

## Storage and accounts

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| V01 | Device-encrypted store | AM:358-383 | ram-vault | planned | round trip; atomic write survives a killed writer; other user cannot open |
| V02 | Password-encrypted store, unlock screen | AM:401-535; Classes/Cryptography.cs:10-46 | ram-vault | planned | right and wrong password |
| V03 | Choose or change encryption | AM:385, 467-535; SF:189 | ram-app | planned | switching keeps all accounts |
| V04 | Legacy import: DPAPI, password, plain | AM:263-356 | ram-vault | planned | `legacy-vectors/`; generated DPAPI blob |
| V05 | Backups and restore | AM:309-341, 370-371 | ram-vault | planned | corrupt primary restores; corrupt file never replaces a good backup |
| V06 | Account model: alias, description, saved password | Acc:22-87 | ram-core | planned | legacy JSON parses with all fields |
| V07 | Custom fields viewer and editor | Forms/AccountFields.cs:112; Acc:828-830; AM:1855 | ram-app | planned | add, edit, remove, persist |
| V08 | Import cookies (form, multi-line) | Forms/ImportForm.cs:73; AM:1389 | ram-app, ram-api | planned | bulk paste with one bad line |
| V09 | Import cookie by drag-and-drop | AM:226-240 | ram-app | planned | dropped text with cookie is detected |
| V10 | Bulk import by user:pass (browser logins) | AM:1396-1417 | ram-browser | planned | combo parsing keeps `:` in passwords |
| V11 | Add account by browser login | AM:1307; Classes/AccountBrowser.cs:180; Classes/CefBrowser.cs:386 | ram-browser | planned | cookie captured from a mock page |
| V12 | Save password typed at login | Classes/AccountBrowser.cs:449-465; SF:117 | ram-browser | planned | stored only when enabled |
| V13 | Remove accounts, including the last | AM:1276, 1564 | ram-vault | planned | removing the last one persists |
| V14 | Automatic cookie refresh, per-account opt-out | AM:797-817; Acc:362-394; SF:170 | ram-api | planned | only stale accounts; new cookie saved at once |
| V15 | Account dump to text file | AM:2097-2125 | ram-app | dropped (writes account data in clear text) | - |

## List, grouping, sorting

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| L01 | Groups, move to group, copy group | AM:189-215, 1746-1762 | ram-core, ram-app | planned | new and existing group |
| L02 | Numeric group sort prefix | AM:196-205 | ram-core | planned | `007 Bank` sorts and displays; `Alts 2` unchanged |
| L03 | Show or hide groups | AM:1957 | ram-app | planned | toggle persists |
| L04 | Drag-and-drop ordering and regrouping | AM:179-186, 1900-1925 | ram-app | planned | order survives restart |
| L05 | Sort alphabetically | AM:1927 | ram-app | planned | stable within groups |
| L06 | Last-used column and sort | AM columns; Acc:`LastUse` | ram-app | planned | updated on launch |
| L07 | Aging indicator (unused 20+ days) | Classes/AccountRenderer.cs:13-21; SF:125 | ram-app | planned | 19/21 day boundary |
| L08 | Set alias and description | AM:1446-1460 | ram-app | planned | length limits 50 / 5000 |
| L09 | Hide usernames | AM:690, 1553 | ram-app | planned | names masked |
| L10 | Copy username, password, combo, user ID, profile link | AM:1681-1726, 1845 | ram-app | planned | multi-selection joins lines |
| L11 | Copy security token / auth ticket | AM:1624-1646, 1671 | ram-app | planned | explicit confirmation required |
| L12 | Copy launch link and app link | AM:1648-1660, 1764 | ram-launch | planned | URL golden test |

## Launching

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| J01 | Join place or job ID, game URL accepted | AM:1462-1503; Acc:505-680 | ram-launch | planned | URL and ID parsing; join URI golden |
| J02 | Join private (VIP) server by link | Acc:549-606; AM:1476 | ram-launch, ram-api | planned | access code parsed after redirect |
| J03 | Follow user | AM:1505-1531 | ram-launch | planned | follow URI; offline warning |
| J04 | Multi-account launch queue, delay, cancel | AM:1999-2043 | ram-launch | planned | delay, cancel, per-account failure |
| J05 | Async join (next after launcher exits) | SF:91; AM:2021-2025; Acc:657-661 | ram-launch | planned | advances on process event, with timeout |
| J06 | Saved place/job ID per account (Shift clears all) | AM:1862-1898, 2013-2017 | ram-core, ram-app | planned | saved values override the form |
| J07 | Shuffle job ID | AM:2073; Acc:505-548; Classes/Utilities.cs:115-154 | ram-launch | planned | picks only servers with room |
| J08 | Shuffle picks smallest server | SF:155 (stored, never read) | ram-launch | planned | lowest player count chosen |
| J09 | Join small servers in starter-place games (teleport flag) | Forms/ArgumentsForm.cs:67; Acc:656 | ram-launch | planned | `isTeleport` in URI |
| J10 | Old join (direct RobloxPlayerBeta) | Forms/ArgumentsForm.cs:87; Acc:613-641 | ram-launch | dropped (never worked; protocol launch covers it) | - |
| J11 | Multi Roblox (singleton mutex) | AM:1254-1274; SF:161 | ram-launch | planned | mutex held and released |
| J12 | Close previous instance of the same account | Acc:523-546 | ram-watch, ram-launch | planned | matches tracker ID only |
| J13 | FPS cap | Classes/ClientSettingsPatcher.cs:31-39; SF:305 | ram-launch | planned | user value written, other keys kept |
| J14 | Custom ClientAppSettings file | Classes/ClientSettingsPatcher.cs:29-30; SF:321-345 | ram-launch | planned | second launch overwrites |

## Servers and games

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| S01 | Server list, public and VIP | SL:205-285 | ram-api | planned | cursor paging, stop |
| S02 | Join selected server / set server from another place | SL:286-306 | ram-launch | planned | both paths |
| S03 | Server region and ping | SL:625-760; SF:35 | ram-api, ram-app | planned | format template; join errors shown |
| S04 | Copy job ID / place ID | SL:388, 619, 764 | ram-app | planned | clipboard value |
| S05 | Games search and join | SL:394-465, 518 | ram-api, ram-app | planned | search paging |
| S06 | Favourites: add, rename, remove, private servers | SL:466-618 | ram-vault, ram-app | planned | legacy import; empty list persists |
| S07 | Recent games | AM:854-890, 2178; Forms/RecentGamesForm.cs:71 | ram-vault, ram-app | planned | order and limit |
| S08 | Current place name lookup | AM:1728-1744 | ram-api | planned | debounce |
| S09 | Player finder in a game | SL:308-387 | ram-api | planned | match across pages |
| S10 | Universe viewer and universe ID | SL:775-830 | ram-api, ram-app | planned | lists places |
| S11 | Outfit viewer and wear outfit | SL:919-950; Classes/AvatarControl.cs:21-30; Acc:778-811 | ram-api, ram-app | planned | avatar request bodies |
| S12 | Missing (unowned) assets after wearing | Forms/MissingAssets.cs; Classes/MissingAssetControl.cs:59 | ram-app | planned | listed from response |
| S13 | Game thumbnails, batched; disable images | Classes/Batch.cs:40-200; SF:149 | ram-api | planned | batches of 100 |
| S14 | Game tile menu (copy ID, link, details) | Classes/GameControl.cs:59-80 | ram-app | planned | clipboard values |

## Account utilities

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| U01 | Change password (updates cookie) | AU:119; Acc:298-334 | ram-api | planned | new cookie persisted immediately |
| U02 | Change email | AU:126; Acc:336-360 | ram-api | planned | failure reported |
| U03 | Sign out other sessions | AU:82; Acc:362-394 | ram-api | planned | cookie rotation |
| U04 | PIN unlock | AU:92-112; Acc:180-230 | ram-api | planned | locked and unlocked |
| U05 | Follow privacy | AU:75; Acc:262-297 | ram-api | planned | each option |
| U06 | Set display name | AU:149; Acc:753-763 | ram-api | planned | error shown |
| U07 | Friend request | AU:161; Acc:741-751 | ram-api | planned | JSON content type |
| U08 | Block, unblock, unblock all, list | AU:133; Acc:396-503 | ram-api | planned | toggle logic |
| U09 | Quick Log In | AM:1940-1955; Acc:813-826 | ram-api, ram-app | planned | every non-2xx handled; always confirms |

## Browser

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| B01 | Open browser as account | AM:1611, 1779 | ram-browser | planned | isolated profile per account |
| B02 | Custom URL (Shift: run JS) | AM:1788-1843 | ram-browser | planned | URL opens; JS only after confirmation |
| B03 | Join group with selected accounts | AM:1811 | ram-browser | planned | one window per account |
| B04 | Browser proxies | Classes/AccountBrowser.cs:80-100 | ram-browser | planned | dead proxy skipped |
| B05 | Chromium download / CefSharp choice | AM:1337-1387; SF / `UseCefSharpBrowser` | ram-browser | dropped (WebView2 replaces both) | - |

## Watcher and account control

The useful part of Account Control is rebuilt from process state, logs and presence.

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| W01 | Process discovery and log reading (was Sysinternals handle) | Classes/RobloxWatcher.cs:30-127; SL:844-898 | ram-watch | planned | synthetic logs map PID to account; no external tool |
| W02 | Close when the beta home menu appears | Classes/RobloxProcess.cs:186-195 | ram-watch | planned | log fixture |
| W03 | Close on lost connection after timeout | Classes/RobloxProcess.cs:75-85 | ram-watch | planned | log fixture and timer |
| W04 | Verify data model / log matching | SL:960; Resources/WatcherRegexMatches.txt | ram-watch | planned | fixtures |
| W05 | Close if memory below limit | SL:976-990 | ram-watch | planned | threshold |
| W06 | Close if window title differs | SL:992-1006 | ram-watch | planned | title mismatch |
| W07 | Ignore already running processes | SL:968 | ram-watch | planned | pre-existing PID untouched |
| W08 | Save and restore window positions | Classes/RobloxWatcher.cs:99-102; Acc (`AdjustWindowPosition`) | ram-watch | planned | rectangle round trip |
| W09 | Open logs folder | SL:1016 | ram-app | planned | path |
| C01 | Controlled account list: place, job | AC:59-90, 290-370, 522-546 | ram-watch, ram-app | planned | legacy JSON import |
| C02 | Status per account | Nexus/AccountStatus.cs; Nexus/ControlledAccount.cs:43-60 | ram-watch | planned | derived from process, log, presence |
| C03 | Auto relaunch with per-account delay, launcher delay | AC:390-415, 481-515 | ram-watch | planned | one relaunch per tick; backoff |
| C04 | Internet check, presence check | AC:484-496, 630-645 | ram-watch | planned | offline pauses; unknown presence safe |
| C05 | Auto minimise | AC:582, 594-598, 620 | ram-watch | planned | interval honoured |
| C06 | Auto close per instance or global; max instances | AC:588, 600-628, 662-690 | ram-watch | planned | only the excess is closed |
| C07 | Start account control on launch | AM:1250; AC:548 | ram-app | planned | setting honoured |
| C08 | Nexus WebSocket server, commands, custom UI elements, output | AC:92-135, 279-289, 416-469; Nexus/WebsocketServer.cs; Nexus/Command.cs | - | dropped (Nexus/executor support) | - |
| C09 | Auto-execute scripts | AC:426-462; Nexus/ControlledAccount.cs:22 | - | dropped (script executor) | - |
| C10 | Nexus.lua download and docs | AC:470-480 | - | dropped (Nexus.lua) | - |

## Local API

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| A01 | HTTP server, port, v1 and `/v2/` replies | AM:746-774, 896-915; Classes/WebServer.cs:13-64 | ram-server | planned | status codes and body shapes |
| A02 | Authentication and permission toggles | AM:912-924; SF:199-300 | ram-server | planned | full matrix: missing, wrong, right |
| A03 | Routes in appendix B | AM:926-1146 | ram-server | planned | each route denied by default |
| A04 | Command-line control | none in the original | ram-cli | planned | new; same operations as the API |

## Application

| ID | Feature | Original location | Crate | Status | Test |
|---|---|---|---|---|---|
| P01 | Themes and theme editor | Forms/ThemeEditor.cs:25-330 | ram-app | planned | legacy `RAMTheme.ini` import |
| P02 | Settings window and file | SF:24-370; Classes/IniFile.cs:191-303 | ram-core, ram-app | planned | legacy INI import |
| P03 | Window and font scaling | AM:131-141; Classes/Program.cs:28-52 | ram-app | planned | DPI aware |
| P04 | Developer mode | SF:199; AM:679 | ram-app | planned | hidden actions gated |
| P05 | Start with Windows | SF:179-187 | ram-app | planned | entry added and removed |
| P06 | Presence dots | Classes/Presence.cs:23-63; AM:2153-2171; SF:289 | ram-api, ram-app | planned | visible rows only, configured rate |
| P07 | Update check and self-updater | AM:693-744; Forms/Updater.cs; SF:356 | ram-app | planned | version compare (check only; no auto-install) |
| P08 | Single data folder, logging | Classes/Program.cs:56-200 | ram-app | planned | no secrets in logs |
| P09 | First-run prompts, remembered answers | Classes/Utilities.cs:215-244 | ram-app | planned | security prompts never remembered |
| P10 | Help, Discord and donate links | AM:1777, 2045-2056 | ram-app | dropped (belongs to the original project) | - |
| X01 | NopeCHA captcha solving | Classes/AccountBrowser.cs:202-285 | - | dropped (by decision) | - |
| X02 | Bulk account creation | no such feature found in this source | - | dropped (by decision) | - |
| X03 | DLL injection, memory access, client patching, anti-cheat evasion | no such feature found in this source (J13/J14 use Roblox's settings file) | - | dropped (by decision) | - |

## Hotkeys and modifiers

No global hotkeys and no menu shortcut keys were found. All of these are window-local.

| Input | Where | Action |
|---|---|---|
| Enter in password box | AM:403 | unlock |
| Shift + Save button | AM:1864 | clear all saved place/job IDs |
| Shift + Custom URL | AM:1827 | JavaScript variant |
| Enter in PIN box | AU:103 | unlock PIN |
| Enter in game search | SL:456 | search |
| Enter in Nexus command box | AC:460-468 | send (dropped) |

## Appendix A: settings keys (`RAMSettings.ini`)

"-" means no value is written at start, so the reader sees false, 0 or empty.

### General

| Key | Default | Meaning |
|---|---|---|
| `CheckForUpdates` | true | check GitHub at start |
| `AccountJoinDelay` | 8 | seconds between queued launches |
| `AsyncJoin` | false | wait for the launcher instead of a delay |
| `DisableAgingAlert` | false | hide the aging indicator |
| `SavePasswords` | true | keep passwords typed at login |
| `ServerRegionFormat` | `<city>, <countryCode>` | region text template |
| `MaxRecentGames` | 8 | recent games kept |
| `ShuffleChoosesLowestServer` | false | stored only; never read |
| `ShufflePageCount` | 5 | server pages scanned when shuffling |
| `IPApiLink` | `http://ip-api.com/json/<ip>` | geolocation URL |
| `WindowScale` | from screen height | UI scale |
| `ScaleFonts` | true | scale fonts with the window |
| `AutoCookieRefresh` | true | refresh stale cookies |
| `AutoCloseLastProcess` | true | close the account's previous instance |
| `ShowPresence` | true | presence dots |
| `PresenceUpdateRate` | 5 | minutes; ignored (fixed 2 min) |
| `UnlockFPS` | false | write the FPS cap |
| `MaxFPSValue` | 120 | FPS cap |
| `UseCefSharpBrowser` | false | alternative login browser |
| `CustomClientSettings` | - | path to custom ClientAppSettings |
| `DisableImages` | - | skip thumbnails |
| `EnableMultiRbx` | - | hold the singleton mutex |
| `HideRbxAlert` | - | suppress the Multi Roblox alert |
| `HideUsernames` | - | mask names |
| `ShuffleJobId` | - | shuffle toggle |
| `SavedPlaceId` | - (UI shows `5315046213`) | last Place ID |
| `SavedFollowUser` | - | last followed user |
| `NopechaKey`, `NopechaAutoSolve` | - | captcha service (dropped) |
| `UseProxies` | - | browser proxies |
| `ProxyTimeout` | 3000 (code fallback) | ms per proxy test |
| `ProxyTestLimit` | 10 (code fallback) | proxies tried |

### Developer

| Key | Default | Meaning |
|---|---|---|
| `DevMode` | false | show developer actions |
| `EnableWebServer` | false | start the local API |

### WebServer

| Key | Default | Meaning |
|---|---|---|
| `WebServerPort` | 7963 | listen port |
| `Password` | absent | API password, clear text, `[0-9a-zA-Z ]` |
| `EveryRequestRequiresPassword` | false | require it everywhere |
| `AllowGetCookie` | false | cookie output |
| `AllowGetAccounts` | false | account listing |
| `AllowLaunchAccount` | false | launch and follow |
| `AllowAccountEditing` | false | fields, alias, description |
| `AllowExternalConnections` | false | listen for non-local requests |

### AccountControl

| Key | Default | Meaning |
|---|---|---|
| `AllowExternalConnections` | false | Nexus listens externally (dropped) |
| `NexusPort` | 5242 | Nexus port (dropped) |
| `SaveOutput` | - | save Nexus output (dropped) |
| `StartOnLaunch` | - | open account control at start |
| `RelaunchDelay` | 60 | seconds |
| `LauncherDelayNumber` | 9 | seconds between relaunches |
| `LauncherDelay` | - | written by mistake instead of the above |
| `InternetCheck` | - | pause when offline |
| `UsePresence` | - | judge in-game by presence |
| `AutoMinimizeEnabled`, `AutoMinimizeInterval` | - | minimise windows periodically |
| `AutoCloseEnabled`, `AutoCloseInterval` | - | close periodically (minutes) |
| `AutoCloseType` | - (0) | 0 per instance, 1 all |
| `MaxInstances` | - (clamped to the control's minimum) | instance limit |

### Watcher

| Key | Default | Meaning |
|---|---|---|
| `Enabled` | - | watcher on |
| `ExitOnBeta` | - | close beta home menu |
| `ExitIfNoConnection` | - | close disconnected instances (read with a stray space) |
| `NoConnectionTimeout` | 60 (UI fallback) | seconds |
| `SaveWindowPositions` | - | remember window rectangles |
| `VerifyDataModel` | true | check logs for a loaded game |
| `IgnoreExistingProcesses` | true | leave earlier processes alone |
| `CloseRbxWindowTitle`, `ExpectedWindowTitle` | -, `Roblox` | close on other titles |
| `CloseRbxMemory`, `MemoryLowValue` | -, 200 | close below this many MB |
| `ScanInterval` | 6 (UI fallback) | seconds between process scans |
| `ReadInterval` | 250 (UI fallback) | ms between log reads |

### Prompts

| Key | Meaning |
|---|---|
| `VCPrompted` | VC++ redistributable prompt shown |
| 32-hex MD5 | remembered yes/no answer |

## Appendix B: local API routes

`http://localhost:<WebServerPort>/<Method>?...`; a `/v2/` prefix wraps replies as `{"Success":bool,"Message":string}`. All parameters are query parameters unless marked body. The verb is not checked.

Common checks, in order: non-local needs `AllowExternalConnections`; `/favicon.ico` and `/Running` answer at once; with `EveryRequestRequiresPassword`, `Password` must match and be 6+ characters. **PW** below is the weaker check at AM:924, which an omitted `Password` passes (defect 5). Every route after `ImportCookie` needs `Account` (username or user ID) whose CSRF token can be fetched.

| Method | Parameters | Permission check | Notes |
|---|---|---|---|
| `Running` | - | external check only | |
| `GetAccounts` | `Group`, `Password` | PW, `AllowGetAccounts` | comma list |
| `GetAccountsJson` | `Group`, `Password`, `IncludeCookies` | `AllowGetAccounts`; cookies also `AllowGetCookie` | inverted password test (defect 6) |
| `ImportCookie` | `Cookie` | **none** | |
| `GetCookie` | `Account`, `Password` | PW, `AllowGetCookie` | |
| `LaunchAccount` | `Account`, `PlaceId`, `JobId`, `FollowUser`, `JoinVIP`, `Password` | PW, `AllowLaunchAccount` | |
| `FollowUser` | `Account`, `Username`, `Password` | PW, `AllowLaunchAccount` | |
| `GetCSRFToken` | `Account` | **none** | returns a secret |
| `GetAlias`, `GetDescription` | `Account` | **none** | |
| `BlockUser`, `UnblockUser` | `Account`, `UserId` | **none** | |
| `GetBlockedList`, `UnblockEveryone` | `Account` | **none** | |
| `SetServer` | `Account`, `PlaceId`, `JobId` | **none** | |
| `SetRecommendedServer` | `Account`, `PlaceId` (optional) | **none** | uses the loaded server list |
| `GetField` | `Account`, `Field` | **none** | |
| `SetField` | `Account`, `Field`, `Value` | `AllowAccountEditing` | |
| `RemoveField` | `Account`, `Field` | `AllowAccountEditing` | |
| `SetAvatar` | `Account`, body: avatar JSON | **none** | |
| `SetAlias` | `Account`, body | `AllowAccountEditing` | |
| `SetDescription` | `Account`, body | `AllowAccountEditing`, **not enforced** (F1) | |
| `AppendDescription` | `Account`, body | `AllowAccountEditing` | |

Anything else returns 404.

The rebuild should require authentication on every route, take secrets from headers or bodies, and default each permission to off.
