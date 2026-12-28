# Legacy RAM file formats

Everything an importer needs, without reading the C#. Source references are relative to `ref/Roblox-Account-Manager/RBX Alt Manager/`.

All files live in the process working directory (`Environment.CurrentDirectory`, normally the folder of the exe). The official 3.7.2 binary uses a `Program.DataDirectory` path for `AccountData.json` and `RecentGames.json` instead (the first writable of the exe's base directory, the app domain directory, the executable's folder and `%LocalAppData%\Roblox Account Manager`), so an importer should let the user pick the file.

## 1. AccountData.json

The content is always the same JSON document (section 2), in one of three containers.

### 1.1 Detection order (`AccountManager.cs:263-305`)

1. Missing or empty file: no accounts.
2. The first 64 bytes equal `RAMHeader`: **password-locked** (1.3).
3. Otherwise try **DPAPI** unprotect (1.2).
4. Only if DPAPI throws, parse the raw bytes as UTF-8 **plain JSON** (1.4).
5. If that fails too, the app copies the file to `AccountData.json.bak`.

The original crashes on a file shorter than 64 bytes (`AccountManager.cs:270`). An importer must length-check before comparing the header, so that `[]` is valid plain JSON. If the data does not start with the header, is not a DPAPI blob for this machine and is not JSON, report that; a DPAPI file copied from another PC ends up there.

If the loaded list is empty and `AccountData.json.backup` is non-empty, the app offers to load the backup (`AccountManager.cs:309-341`). The backup is in the same three formats.

### 1.2 DPAPI (the default)

Writer (`AccountManager.cs:380`): `ProtectedData.Protect(utf8Json, Entropy, DataProtectionScope.LocalMachine)`. The file is the raw DPAPI blob, with no header.

Optional entropy, 56 bytes (`AccountManager.cs:93`), ASCII `ROBLOX ACCOUNT MANAGER | :) | BROUGHT TO YOU BUY ic3w0lf` (the typo "BUY" is part of the bytes, there is no terminating NUL):

```
52 4f 42 4c 4f 58 20 41 43 43 4f 55 4e 54 20 4d
41 4e 41 47 45 52 20 7c 20 3a 29 20 7c 20 42 52
4f 55 47 48 54 20 54 4f 20 59 4f 55 20 42 55 59
20 69 63 33 77 30 6c 66
```

The reader passes `DataProtectionScope.CurrentUser` (`AccountManager.cs:294`). Windows takes the scope from the blob, so this still opens the LocalMachine blob (documented DPAPI behaviour, not tested here). In Rust: `CryptUnprotectData` with `pOptionalEntropy` set to the bytes above, description and prompt null, flags `CRYPTPROTECT_UI_FORBIDDEN`.

LocalMachine blobs open only on the Windows installation that wrote them, for any local user.

**Test vectors** are machine-bound, so none are saved. Generate one inside the test: take `legacy-vectors/plain.AccountData.json`, call `CryptProtectData` with the entropy above and `CRYPTPROTECT_LOCAL_MACHINE`, feed the result to the importer, and compare with the plaintext. Add a second case without the LocalMachine flag, and a negative case with one entropy byte changed.

### 1.3 Password-locked (`Classes/Cryptography.cs:10-46`)

| Offset | Length | Content |
|---|---|---|
| 0 | 64 | `RAMHeader` |
| 64 | 16 | Argon2 salt (random per save) |
| 80 | 24 | XSalsa20-Poly1305 nonce (random per save) |
| 104 | 16 | Poly1305 tag |
| 120 | n | ciphertext, n = length of the UTF-8 JSON |

`RAMHeader` (`Classes/Cryptography.cs:10`), ASCII `Roblox Account Manager created by ic3w0lf22 @ github.com .......`:

```
52 6f 62 6c 6f 78 20 41 63 63 6f 75 6e 74 20 4d
61 6e 61 67 65 72 20 63 72 65 61 74 65 64 20 62
79 20 69 63 33 77 30 6c 66 32 32 20 40 20 67 69
74 68 75 62 2e 63 6f 6d 20 2e 2e 2e 2e 2e 2e 2e
```

Key derivation:

1. `prehash = SHA-512(UTF-8(password))`, 64 bytes. No BOM, no NUL, no Unicode normalisation. This is `Sodium.CryptoHash.Hash(string)` (`AccountManager.cs:422`, `:492`), which is `crypto_hash` over `Encoding.UTF8.GetBytes`.
2. `key = Argon2i v1.3 (password = prehash, salt, t = 6, m = 131072 KiB, p = 1, length 32)`.
3. `plaintext = crypto_secretbox_open_easy(tag || ciphertext, nonce, key)`.

The minimum password length in the UI is 4 (`AccountManager.cs:424`, `:486`). An importer should not enforce it.

**The algorithm is Argon2i, not Argon2id.** Sources:

- `packages.config:12` pins `libsodium-net` 0.10.0 (not Sodium.Core).
- `Sodium.PasswordHash` decompiled with ilspycmd from the nuget.org 0.10.0 package: `ARGON_ALGORITHM_DEFAULT = 1`, `ARGON_OPSLIMIT_MODERATE = 6`, `ARGON_MEMLIMIT_MODERATE = 134217728`, and `crypto_pwhash(..., opsLimit, memLimit, 1)`. In libsodium, algorithm 1 is `crypto_pwhash_ALG_ARGON2I13`. The value is passed explicitly, so a newer native DLL does not change it.
- The native `libsodium.dll` 1.0.11 in the package is byte-identical to `Resources/libsodium.dll` (x86, SHA-256 `7a960129f6d3f8d4…`). The `Sodium.dll` embedded in the 3.7.2 release is byte-identical to the package's.
- The vector keys were reproduced with `argon2-cffi` using `Type.I`, version 19.

### 1.4 Plain JSON

UTF-8, no BOM, no wrapper. Written when a file named `NoEncryption.IUnderstandTheRisks.iautamor` exists in the working directory (`AccountManager.cs:377-378`).

### 1.5 Vectors (`docs/legacy-vectors/`)

Fake accounts only. `vectors.json` records password, pre-hash, salt, nonce and derived key for each file.

| File | Password | Content |
|---|---|---|
| `plain.AccountData.json` | none | plaintext of the others (637 bytes) |
| `password1.AccountData.json` | `test1234` | ASCII password |
| `password2.AccountData.json` | `pässwörd-✓ 密码` | non-ASCII password |

They were produced by a program that compiles the original, unmodified `Classes/Cryptography.cs` against `libsodium-net` 0.10.0 with a replica of `Account`'s serialised members (the real class needs the whole app), using the .NET Framework `csc.exe`.

## 2. Account JSON

The document is a JSON array of objects, written by `JsonConvert.SerializeObject` with no settings (`AccountManager.cs:365`), compact. Property order is not significant. Declarations: `Classes/Account.cs:22-87`.

| Property | JSON type | Default when absent | Notes |
|---|---|---|---|
| `Valid` | bool | `false` | `true` once the cookie was accepted |
| `SecurityToken` | string or null | null | `.ROBLOSECURITY` cookie. **Secret** |
| `Username` | string or null | null | |
| `LastUse` | string (date) | `0001-01-01T00:00:00` | |
| `UserID` | integer (i64) | `0` | |
| `Fields` | object, string to string | `{}` | custom fields, table below |
| `LastAttemptedRefresh` | string (date) | `0001-01-01T00:00:00` | last cookie refresh attempt |
| `BrowserTrackerID` | string or null | null | filled on first launch |
| `Group` | string | `"Default"` | `NullValueHandling.Ignore`: omitted when null, and an explicit `null` keeps `"Default"` |
| `Alias` | string | `""` | setter ignores null and more than 50 UTF-16 units |
| `Description` | string | `""` | setter ignores null and more than 5000 |
| `Password` | string | `""` | setter ignores null and more than 5000. **Secret** |

`[JsonIgnore]`, never in the file: `PinUnlocked`, `TokenSet`, `LastAppLaunch`, `CSRFToken`, `Presence` (`Classes/Account.cs:33-37`). There are no renaming `[JsonProperty]` attributes. The 3.7.2 release adds a field `Region` (string or null); Suigin keeps it as a custom field; ignore unknown properties.

Importer rules:

- Dates are Newtonsoft ISO 8601, with 0 to 7 fraction digits and one of three suffixes: `Z`, `+hh:mm` / `-hh:mm` (the usual case, since `DateTime.Now` is used), or none (unspecified time, which Suigin reads as UTC). `0001-01-01T00:00:00` means "never".
- Over-length strings are dropped silently by the original on load. Keep them.
- Treat `null` for `Fields` as empty.

### 2.1 Group sorting prefixes

The stored `Group` string includes the prefix. Groups sort by that full string. For display the app applies the regex `\d{1,3}\s?` and, if it matches, removes `match.Length` characters **from the start** (`AccountManager.cs:196-205`). So `"1 Alts"` shows as `Alts`.

The regex is not anchored, which mangles names with a later number (`"Alts 2"` shows as `lts 2`). The rebuild should strip only `^\d{1,3}\s?` and keep the number as the sort key. Importing the raw string preserves the data either way.

### 2.2 Known `Fields` keys

| Key | Meaning | Source |
|---|---|---|
| `SavedPlaceId`, `SavedJobId` | per-account join target | `AccountManager.cs:1895-1896` |
| `Window_Position_X`, `Window_Position_Y`, `Window_Width`, `Window_Height` | saved window rectangle, integer strings | `Classes/RobloxWatcher.cs:99-102` |
| `NoCookieRefresh` | `"true"` disables automatic cookie refresh | `AccountManager.cs:806` |

Any other key is user-defined.

## 3. RAMSettings.ini

Parser and writer: `Classes/IniFile.cs:191-303`.

- UTF-8. Each line is trimmed. Empty lines and lines starting with `;` or `#` are skipped.
- `[Name]` opens a section. A section named `RBX Alt Manager` is read as `Roblox Account Manager`. Lines before the first section are ignored.
- A property is split at the first `=`; both sides are trimmed. A line without a non-empty key and value is ignored.
- Section and key names are case-sensitive. The last duplicate wins.
- Writing emits `# comment` lines, `Key=Value` without spaces, and a blank line after each section. A blank value removes the key.
- Booleans are `true`/`false` in any case. Numbers are read with the invariant culture. An unparsable value throws in the original; an importer should fall back to the default.

Sections: `General`, `Developer`, `WebServer`, `AccountControl`, `Watcher`, `Prompts`. `WebServer/Password` is a secret in clear text. The keys are listed after the next paragraph.

`Prompts` keys are `VCPrompted`, or an MD5 hex of `"<caption>.<instruction>.<text>"` of a remembered yes/no dialog with value `true`/`false` (`Classes/Utilities.cs:215-238`). Do not import them.

In the tables, "-" means the original writes no value at start and reads false, 0 or empty. "Imported" is what Suigin does (`ram-vault/src/sidecar.rs`), and only when the user chooses to replace their settings. A key that is not imported keeps Suigin's own default.

3.7.2 also writes `General/AccountJoinDelayMS` (milliseconds, imported in place of `AccountJoinDelay`), and `HasUWPInstances`, `UWPMultiInstance` and `WebServer/UseCamelCase` (not imported).

#### General

| Key | Default | Meaning | Imported |
|---|---|---|---|
| `CheckForUpdates` | true | check GitHub at start | yes |
| `AccountJoinDelay` | 8 | seconds between queued launches | yes, unless `AccountJoinDelayMS` is there |
| `AsyncJoin` | false | wait for the launcher instead of a delay | no |
| `DisableAgingAlert` | false | hide the aging indicator | yes, when true |
| `SavePasswords` | true | keep passwords typed at login | yes |
| `ServerRegionFormat` | `<city>, <countryCode>` | region text template | yes, as text |
| `MaxRecentGames` | 8 | recent games kept | yes |
| `ShuffleChoosesLowestServer` | false | stored only; never read | no |
| `ShufflePageCount` | 5 | server pages scanned when shuffling | yes |
| `IPApiLink` | `http://ip-api.com/json/<ip>` | geolocation URL | only an `https` one with `<ip>`; the default is dropped, another is reported. Server regions stay off |
| `WindowScale` | from screen height | UI scale | no |
| `ScaleFonts` | true | scale fonts with the window | no |
| `AutoCookieRefresh` | true | refresh stale cookies | left off, and the import says so |
| `AutoCloseLastProcess` | true | close the account's previous instance | yes |
| `ShowPresence` | true | presence dots | yes |
| `PresenceUpdateRate` | 5 | minutes; ignored (fixed 2 min) | no |
| `UnlockFPS` | false | write the FPS cap | yes |
| `MaxFPSValue` | 120 | FPS cap | yes, when `UnlockFPS` is true |
| `UseCefSharpBrowser` | false | alternative login browser | no |
| `CustomClientSettings` | - | path to custom ClientAppSettings | yes, if the file exists |
| `DisableImages` | - | skip thumbnails | yes |
| `EnableMultiRbx` | - | hold the singleton mutex | left off, and the import says so |
| `HideRbxAlert` | - | suppress the Multi Roblox alert | no |
| `HideUsernames` | - | mask names | yes |
| `ShuffleJobId` | - | shuffle toggle | yes |
| `SavedPlaceId` | - (UI shows `5315046213`) | last Place ID | no |
| `SavedFollowUser` | - | last followed user | no |
| `NopechaKey`, `NopechaAutoSolve` | - | captcha service | no |
| `UseProxies` | - | browser proxies | no |
| `ProxyTimeout` | 3000 (code fallback) | ms per proxy test | no |
| `ProxyTestLimit` | 10 (code fallback) | proxies tried | no |

#### Developer

| Key | Default | Meaning | Imported |
|---|---|---|---|
| `DevMode` | false | show developer actions | yes, but nothing uses it yet |
| `EnableWebServer` | false | start the local API | left off, and the import says so |

#### WebServer

| Key | Default | Meaning | Imported |
|---|---|---|---|
| `WebServerPort` | 7963 | listen port | yes |
| `Password` | absent | API password, clear text, `[0-9a-zA-Z ]` | no |
| `EveryRequestRequiresPassword` | false | require it everywhere | no |
| `AllowGetCookie` | false | cookie output | left off, and the import says so |
| `AllowGetAccounts` | false | account listing | no |
| `AllowLaunchAccount` | false | launch and follow | no |
| `AllowAccountEditing` | false | fields, alias, description | no |
| `AllowExternalConnections` | false | listen for non-local requests | no; Suigin listens on this PC only |

#### AccountControl

| Key | Default | Meaning | Imported |
|---|---|---|---|
| `AllowExternalConnections` | false | Nexus listens externally | no |
| `NexusPort` | 5242 | Nexus port | no |
| `SaveOutput` | - | save Nexus output | no |
| `StartOnLaunch` | - | open account control at start | no |
| `RelaunchDelay` | 60 | seconds | no |
| `LauncherDelayNumber` | 9 | seconds between relaunches | no |
| `LauncherDelay` | - | written by mistake instead of the above | no |
| `InternetCheck` | - | pause when offline | no |
| `UsePresence` | - | judge in-game by presence | no |
| `AutoMinimizeEnabled`, `AutoMinimizeInterval` | - | minimise windows every so many seconds | yes, when enabled; 30 s if no interval of 2 to 3000 |
| `AutoCloseEnabled`, `AutoCloseInterval` | - | close periodically (minutes) | the time only; closing is left off, and the import says so |
| `AutoCloseType` | - (0) | 0 per instance, 1 all | yes |
| `MaxInstances` | - (clamped to the control's minimum) | instance limit | no |

#### Watcher

| Key | Default | Meaning | Imported |
|---|---|---|---|
| `Enabled` | - | watcher on | gates the closing rules below |
| `ExitOnBeta` | - | close beta home menu | yes, when `Enabled` is true |
| `ExitIfNoConnection` | - | close disconnected instances; the original looks for the key with a leading space, so there it never works | yes, when `Enabled` is true |
| `NoConnectionTimeout` | 60 (UI fallback) | seconds | yes, with the above |
| `SaveWindowPositions` | - | remember window rectangles | yes |
| `VerifyDataModel` | true | check logs for a loaded game | no |
| `IgnoreExistingProcesses` | true | leave earlier processes alone | yes |
| `CloseRbxWindowTitle`, `ExpectedWindowTitle` | -, `Roblox` | close on other titles | yes, when `Enabled` is true |
| `CloseRbxMemory`, `MemoryLowValue` | -, 200 | close below this many MB | yes, when `Enabled` is true |
| `ScanInterval` | 6 (UI fallback) | seconds between process scans | yes |
| `ReadInterval` | 250 (UI fallback) | ms between log reads | no |

## 4. RecentGames.json

Array, oldest first; a re-played place moves to the end (`AccountManager.cs:869-890`). At most `MaxRecentGames + 1` entries. Written compact, not atomically.

```json
[{"Details":{"filteredName":"Fake Place","name":"Fake Place","placeId":1818,"description":null,
  "sourceName":null,"sourceDescription":null,"url":null,"builder":null,"builderId":0,
  "hasVerifiedBadge":false,"isPlayable":false,"reasonProhibited":null,"universeId":0,
  "universeRootPlaceId":0,"price":0,"imageToken":null},"ImageUrl":null}]
```

(Illustrative, from the class definitions at `Classes/GameClass.cs:9-73`, not a captured file.) `filteredName` is derived from `name`: bracketed tags removed, then everything outside `[a-zA-Z0-9% ._]`. The only value needed is `Details.placeId`; `Details.name` is a nicety.

## 5. FavoriteGames.json

Array (`Classes/GameClass.cs:106-125`, `Forms/ServerList.cs:172`, `:475-484`):

| Property | Type | Meaning |
|---|---|---|
| `Name` | string | user-editable label; `"???"` if never set; ` (VIP)` suffix for private servers |
| `PlaceID` | integer | |
| `PrivateServer` | string | `""` for none; otherwise what was in the Job ID box when saved (a VIP link or a job ID) |
| `Details`, `ImageUrl` | as in section 4 | cache |

The original never persists an empty list (`Forms/ServerList.cs:479`), so the file can hold a favourite the user removed last.

## 6. RAMTheme.ini

Same INI dialect, one section `[Roblox Account Manager]` (the assembly name; old `[RBX Alt Manager]` accepted). Loader and saver: `Forms/ThemeEditor.cs:98-162`. Colours are `#RRGGBB` when written; the loader uses `ColorTranslator.FromHtml`, so HTML colour names are also valid. Suigin imports `FormsBG`, `AccountsBG`, `FormsFG` and `ButtonsBC`, in `#RRGGBB` form only.

| Key | Value | Shipped default (`Properties/Resources.resx:152-169`) |
|---|---|---|
| `AccountsBG` / `AccountsFG` | colour | `#1E1F28` / `#FFFFFF` |
| `ButtonsBG` / `ButtonsFG` / `ButtonsBC` | colour (BC = border) | `#292929` / `#FFFFFF` / `#282828` |
| `ButtonStyle` | `Flat`, `Popup`, `Standard`, `System` | `Popup` |
| `FormsBG` / `FormsFG` | colour | `#292929` / `#FFFFFF` |
| `TextBoxesBG` / `TextBoxesFG` / `TextBoxesBC` | colour | `#3A3A3A` / `#FFFFFF` / `#282828` |
| `LabelsBC` / `LabelsFC` | label background / foreground | absent: follow the text box colours |
| `LabelsTransparent` | bool | `True`; absent while `TextBoxesBG` exists means `False` |
| `DarkTopBar`, `ShowHeaders` | bool | `True` |
| `LightImages` | bool | `True`; absent: true when `FormsBG` brightness < 0.5 |

## 7. AccountControlData.json

Array of controlled accounts (`Nexus/ControlledAccount.cs:21-31`, `Nexus/AccountControl.cs:59-90`), matched to accounts by `Username`:

| Property | Type | Default |
|---|---|---|
| `Username` | string | |
| `PlaceId` | integer | 0 |
| `JobId` | string or null | null |
| `RelaunchDelay` | number, seconds | 30 |
| `AutoRelaunch` | bool | false |
| `IsChecked` | bool | false |
| `AutoExecute` | string (script) | `""` |
| `ClientCanReceive` | bool | false |

Suigin does not read this file. Set the relaunch rules on each account instead.

## 8. Other files

| File | Written by | Import |
|---|---|---|
| `AccountData.json.backup` | previous contents of `AccountData.json`, refreshed when older than 8 h (`AccountManager.cs:370-371`) | offer as a source |
| `AccountData.json.old` | the displaced file when restoring a locked backup (`AccountManager.cs:317-322`) | offer as a source |
| `AccountData.json.bak` | copy of a file that failed to load (`AccountManager.cs:300`) | offer as a source |
| `CustomClientAppSettings.json` | copy of a user-chosen JSON file (`Forms/SettingsForm.cs:339-342`) | yes, with `General/CustomClientSettings` |
| `<Roblox version>\ClientSettings\ClientAppSettings.json` | `Classes/ClientSettingsPatcher.cs:27-39` | no |
| `AccountDumps\<Username>.txt` | account details dump (`AccountManager.cs:2100-2125`) | no |
| `Nexus.lua` | `Nexus/AccountControl.cs:470-474` | no |
| `Output\Output_<MM dd.hh mm>.txt` | Nexus output (`Nexus/AccountControl.cs:137`) | no |
| `handle.bin` | path for the bundled Sysinternals handle tool (`Classes/RobloxWatcher.cs:30`) | no |
| `libsodium.dll`, `log4.config`, `<exe>.config` | unpacked at start (`Classes/Program.cs:138-159`) | no |
| `Auto Update.exe` | self-update (`Classes/Program.cs:103-106`) | no |

Read but never written: `proxies.txt` (`Classes/AccountBrowser.cs:80`), `no773fix.txt` (`Classes/Program.cs:179`), the no-encryption marker. Log files are set up by `log4.config` and were not traced; the self-updater's downloads were not traced either.
