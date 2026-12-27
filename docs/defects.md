# Defects in the original

Paths are relative to `ref/Roblox-Account-Manager/RBX Alt Manager/`. Verdicts come from reading the source. The original app was never run, so consequences that depend on runtime behaviour are marked *(inferred)*.

## Summary

| # | Claim | Verdict |
|---|---|---|
| 0 | Quick Log In crashes | Confirmed; one correction: 404 does not throw |
| 1 | Presence uses the same throwing pattern | Confirmed, same correction |
| 2 | `SaveAccounts` writes in place | Confirmed |
| 3 | `.Seconds < 2` | Confirmed |
| 4 | DPAPI `LocalMachine` | Confirmed |
| 5 | Omitting `Password` passes | Confirmed |
| 6 | Wrong password includes cookies | Confirmed; a missing password does too |
| 7 | `ImportCookie` ungated, secrets in query | Confirmed |
| 8 | `' ExitIfNoConnection'` | Confirmed; the feature can never run |
| 9 | Old join never starts | Confirmed |
| 10 | Redirect parses `response` | Confirmed; the branch may be unreachable |
| 11 | No overwrite, hard-coded 240 | Confirmed |
| 12 | Network calls block the UI | Confirmed, list below |

## 0. Quick Log In

`Classes/Account.cs:819-821`

```csharp
var Response = await API.PostAsync(MakeRequest("auth-token-service/v1/login/enterCode")...);
if (Response.IsSuccessful && Response.Content.TryParseJson(out dynamic Info))
```

`AccountManager.cs:1940`, `:1947-1948`

```csharp
private async void quickLogInToolStripMenuItem_Click(object sender, EventArgs e)
...
if (Clipboard.ContainsText() && Clipboard.GetText() is string ClipCode && ClipCode.Length == 6 && await SelectedAccount.QuickLogIn(ClipCode))
    return;
```

RestSharp 110.2.0 (and 111.4.0, both decompiled): `PostAsync` ends in `.ThrowIfError()`, and the default `CalculateResponseStatus` is `IsSuccessStatusCode || StatusCode == NotFound ? Completed : Error`. So every non-2xx **except 404**, and every transport failure, throws. `IsSuccessful` can only be false on a 404.

The handler is `async void` with no `try`, and the source installs no `ThreadException` handler. A wrong, expired or unrelated code therefore surfaces as the WinForms unhandled-exception dialog, where Quit ends the app *(inferred from WinForms defaults)*.

- Any 6-character clipboard text is sent to `enterCode` before the user is asked for a code. The device confirmation (`Account.cs:822`) still comes before `validateCode`.
- The confirmation can be remembered: `YesNoPrompt` defaults to `CanSave = true, SaveIfNo = true` (`Classes/Utilities.cs:215-238`). The key is the MD5 of caption, instruction and text, and the text contains the device and location. A later code from the same device and location strings (or both `Unknown`) is approved or refused silently.
- The first warning (`AccountManager.cs:1944`) passes `SaveIfNo: false`, so only Yes is remembered.
- Success and failure are never reported to the user.

**Rebuild:** handle statuses explicitly; never read the clipboard without being asked; never remember an authorisation.

## 1. Presence

`Classes/Presence.cs:28` and `:49`

```csharp
var Response = await PresenceClient.PostAsync(new RestRequest("v1/presence/users", Method.Post).AddJsonBody(new { userIds = UserIds }));
```

| Caller | Effect of a throw |
|---|---|
| `AccountManager.cs:2170` | swallowed by an empty `catch` |
| `AccountManager.cs:1513` (`Follow_Click`, `async void`) | unhandled-exception dialog |
| `Nexus/AccountControl.cs:490` | caught at `:513`; the whole relaunch tick is skipped |

## 2. Non-atomic save

`AccountManager.cs:371`, `:374`, `:378`, `:380`, each a `File.WriteAllBytes` onto the live file, for example

```csharp
File.WriteAllBytes(SaveFilePath, ProtectedData.Protect(Encoding.UTF8.GetBytes(SaveData), Entropy, DataProtectionScope.LocalMachine));
```

A crash or power loss mid-write leaves a truncated file. The fallback is `.backup`, refreshed only when older than 8 hours (`:370`). It is refreshed from whatever is on disk (`:364`) without validation, so a corrupt file can replace the good backup.

## 3. Save rate limit

`AccountManager.cs:360`, with `startTime` set once at `:64`

```csharp
if ((!BypassRateLimit && (DateTime.Now - startTime).Seconds < 2) || (!BypassCountCheck && AccountsList.Count == 0)) return;
```

`.Seconds` is the 0-59 component, so during the first two seconds of **every minute** of uptime, non-bypass saves are silently dropped. That covers alias, description, group, field, reorder and password-change saves (`Account.cs:61-85`, `:321`, `:829-830`; `AccountManager.cs:1759`, `:1924`). A rotated cookie from a password change can be lost if nothing saves later.

The second clause is a separate defect: removing the last account (`:1289`, `:1576`) is never saved, so it returns on restart.

## 4. DPAPI scope

`AccountManager.cs:380` uses `DataProtectionScope.LocalMachine` (quoted under 2). Any user or process on the machine that can read the file can decrypt it; the entropy is public in the source.

## 5. Omitted password passes

`AccountManager.cs:922` and `:924`

```csharp
if (WebServer.Get<bool>("EveryRequestRequiresPassword") && (WSPassword.Length < 6 || Password != WSPassword)) return Reply(...);

if ((Method == "GetCookie" || Method == "GetAccounts" || Method == "LaunchAccount" || Method == "FollowUser") && ((WSPassword != null && WSPassword.Length < 6) || (Password != null && Password != WSPassword))) return Reply(...);
```

`WSPassword` is null when no password is configured: a blank value removes the INI key (`Classes/IniFile.cs:107-111`), and `:158` assigns only when the key exists.

Outcome for those four methods. "Pass" means execution continues to the method's own toggle (`AllowGetCookie`, `AllowGetAccounts`, `AllowLaunchAccount`); with the toggle off the request is always refused.

`EveryRequestRequiresPassword` **off**:

| Configured password | Request omits it | Wrong | Right |
|---|---|---|---|
| none (null) | **pass** | reject | n/a |
| 1-5 characters | reject | reject | reject |
| 6 or more | **pass** | reject | pass |

`EveryRequestRequiresPassword` **on**:

| Configured password | Omitted | Wrong | Right |
|---|---|---|---|
| none (null) | exception at `:922` | exception | n/a |
| 1-5 | reject | reject | reject |
| 6 or more | reject | reject | pass |

With toggles on and the default password settings, any local process (and, with external connections enabled, any host) gets cookies without a password.

## 6. Cookies on a wrong password

`AccountManager.cs:948`

```csharp
bool ShowCookies = WSPassword.Length >= 6 && Password != WSPassword && request.QueryString["IncludeCookies"] == "true" && WebServer.Get<bool>("AllowGetCookie");
```

`GetAccountsJson` is not in the list at `:924`; its only gate is `AllowGetAccounts` (`:945`). Below, `AllowGetAccounts` is on, `IncludeCookies=true`, configured password of 6 or more.

| `EveryRequestRequiresPassword` | `AllowGetCookie` | Password omitted | Wrong | Right |
|---|---|---|---|---|
| off | on | **cookies** | **cookies** | list, no cookies |
| off | off | no cookies | no cookies | no cookies |
| on | on | rejected | rejected | list, no cookies |
| on | off | rejected | rejected | list, no cookies |

So cookies go only to callers who do **not** know the password. With a 1-5 character password, no cookies are sent. With no password, `WSPassword.Length` throws; the server logs it and closes the response (`Classes/WebServer.cs:43-59`).

## 7. ImportCookie and query secrets

`AccountManager.cs:975-981`

```csharp
if (Method == "ImportCookie")
{
    Account New = AddAccount(request.QueryString["Cookie"]);
```

No toggle and no password unless `EveryRequestRequiresPassword` is on. `Password` (`:920`) and `Cookie` (`:977`) travel in the URL over plain HTTP (`:755-759`), so they can land in histories and proxy logs. A web page in the user's browser can trigger the GET without reading the reply *(inferred; no Origin check exists)*.

## 8. Leading space in a settings key

`Classes/RobloxProcess.cs:81`

```csharp
if (AccountManager.Watcher.Get<bool>(" ExitIfNoConnection") && ...
```

The checkbox writes `ExitIfNoConnection` (`Forms/ServerList.cs:909`). The INI reader trims names, so the spaced key can never exist and `Get<bool>` returns false. The "close disconnected instances" feature never fires.

## 9. Old join does nothing

`Classes/Account.cs:627-641`

```csharp
await Task.Run(() => //
{
    ProcessStartInfo Roblox = new ProcessStartInfo(RPath);
    if (JoinVIP)
        Roblox.Arguments = string.Format(...);
    ...
});
_ = Task.Run(AdjustWindowPosition);
return "Success";
```

There is no `Process.Start`. The user enables it with the Old Join checkbox (`Forms/ArgumentsForm.cs:89`) and gets "Success" with no game.

## 10. Private-server redirect

`Classes/Account.cs:570-574`

```csharp
RestResponse result = await AccountManager.Web13Client.ExecuteAsync(request);
if (result.StatusCode == HttpStatusCode.OK)
{
    if (ParseAccessCode(response, out string Code))
```

It parses the first (redirect) response, so no access code is found and the launch continues as if the link were a job ID *(inferred)*. RestSharp follows redirects by default, so the `Redirect` branch at `:566` may rarely be reached *(library default, not verified)*.

## 11. Client settings

`Classes/ClientSettingsPatcher.cs:29-30` and `:39`

```csharp
if (!string.IsNullOrEmpty(CustomFN) && File.Exists(CustomFN))
    File.Copy(CustomFN, SettingsFN);
...
File.WriteAllText(SettingsFN, "{\"DFIntTaskSchedulerTargetFps\":240}");
```

`File.Copy` without overwrite throws once the target exists; `Account.cs:514` catches and logs it, so edits to the custom file are never applied to that version folder. A missing or unparsable file gets 240 whatever `MaxFPSValue` says (default 120, `AccountManager.cs:147`).

Related: `:20` gives up unless `RobloxPlayerLauncher.exe` is in the version folder. Current Roblox installs may not have it *(inferred, not checked on a machine)*.

## 12. Network calls on the UI thread

Synchronous HTTP reached from a UI event handler or a WinForms timer:

| Call | Request at | UI caller |
|---|---|---|
| `GetUserID` | `AccountManager.cs:552` | `:1507` Follow; `Forms/ServerList.cs:316` player finder |
| `new Account` / `AddAccount` | `Classes/Account.cs:95` | `AccountManager.cs:239` cookie drop; `Forms/ImportForm.cs:81` (loop) |
| `GetAuthTicket`, `GetCSRFToken` | `Account.cs:120`, `:138` | `AccountManager.cs:1628`, `:1640` (loop), `:1652`; the start of `JoinServer` from `:1526`, `ServerList.cs:301`, `AccountControl.cs:504`; `QuickLogIn` |
| `JoinServer` private-server and follow path | `Account.cs:605` | same `JoinServer` callers |
| PIN check and unlock | `Account.cs:180`, `:207` | `Forms/AccountUtils.cs:96`, `:105` |
| follow privacy, password, email, sign out | `Account.cs:291`, `:310`, `:348`, `:372` | `AccountUtils.cs:79`, `:123`, `:130`, `:89` |
| block, display name, friend request | `Account.cs:423`, `:759`, `:748` | `AccountUtils.cs:141`, `:155`, `:165` |
| `SetServer` | `Account.cs:730` | `ServerList.cs:292` |
| `SetAvatar` | `Account.cs:778-801` | `ServerList.cs:949`; `Classes/AvatarControl.cs:30` |
| avatar headshot | `ServerList.cs:324` | player finder |
| universe ID | `ServerList.cs:783` | `GetUniverseID_Click` |
| place details | `Classes/GameControl.cs:79` | copy place details |
| `PictureBox.Load(url)` | `Classes/MissingAssetControl.cs:59` | missing-asset list |

Not UI-blocking: the update and client-version checks (`AccountManager.cs:695`, `:776`, in `Task.Run`), the VIP server list (`ServerList.cs:262`, background task) and Join Server (`AccountManager.cs:1487`, new thread).

## Further defects (not in the original list)

| ID | Where | Quoted | Consequence |
|---|---|---|---|
| F1 | `AccountManager.cs:1129` | `if (!WebServer.Get<bool>("AllowAccountEditing")) Reply("Method \`SetDescription\` not allowed", ...)` | missing `return`: `SetDescription` ignores the permission (the status is set, the edit still happens) |
| F2 | `:997-1146` | no gate before `GetCSRFToken`, `BlockUser`, `UnblockUser`, `UnblockEveryone`, `SetServer`, `SetAvatar`, `GetField`, ... | with default settings any local caller can act as an account and read its CSRF token |
| F3 | `:158` | `else WSPassword = WebServer.Get("Password");` | read once: changing or clearing the password (`Forms/SettingsForm.cs:281`) has no effect until restart |
| F4 | `:922`, `:948` | `WSPassword.Length` | null reference when no password is set |
| F5 | `:1087-1089` | `Reply(Success ? "Failed" : res, Success)` | `SetRecommendedServer` reports failures inverted; `:1067` `i > 0` also skips the first server |
| F6 | `:940` | `Names.Remove(Names.Length - 1)` | throws when no account matches |
| F7 | `:1007`, `:1021` | `account.JoinServer(...)` not awaited | launch routes always report success |
| F8 | `:270` | `new ReadOnlySpan<byte>(Data, 0, Cryptography.RAMHeader.Length)` | a data file of 1-63 bytes crashes loading |
| F9 | `Nexus/AccountControl.cs:496` | `account.LinkedAccount.Presence.userPresenceType` | `Presence` is null until fetched (`Account.cs:37`); the relaunch tick aborts |
| F10 | `AccountControl.cs:610-611` | `if (ActualCount > MaxInstancesNum.Value) p.Kill();` | over the limit, **every** instance is killed, not the excess |
| F11 | `AccountControl.cs:323` | `Math.Max(Math.Min(v, AutoMinIntervalNum.Minimum), AutoMinIntervalNum.Maximum)` | clamp inverted: the interval always loads as the maximum |
| F12 | `AccountControl.cs:570` vs `:318` | writes `LauncherDelay`, reads `LauncherDelayNumber` | the launcher delay is never remembered |
| F13 | `AccountManager.cs:199` | `Regex.Match(GroupName, @"\d{1,3}\s?")` | unanchored: `"Alts 2"` displays as `lts 2` |
| F14 | `:820` | `new System.Timers.Timer(60000 * 2)` | `PresenceUpdateRate` is ignored |
| F15 | `:700` | `SecurityProtocolType.Tls \| Tls11 \| Tls12 \| Ssl3` | obsolete protocols enabled |
| F16 | `:130` | `"http://ip-api.com/json/<ip>"` | server region lookup over plain HTTP |

## Official 3.7.2 binary

Obtained with `gh release download 3.7.2 -R ic3w0lf22/Roblox-Account-Manager` (published 2024-07-18) and decompiled with `ilspycmd` 9.1.0.7988; Costura-embedded assemblies were inflated from the decompiled resources. The exe was not run.

**It was not built from the tagged source.** Tag `3.7.2` (`79f61f3`) differs from the repo's HEAD by one line (a `Content-Type` header on friend requests, `Account.cs`), yet the binary has a UWP instance manager (`UWPInstanceManager`, `UWPAutoLogin`), a data-directory search, new settings and RestSharp **111.4.0** (the repo pins 110.2.0). Decompiled line numbers do not correspond to original ones, so the crash log's `Account.cs:866` and `AccountManager.cs:2021` could not be checked. The longer source is consistent with them.

| Area | 3.7.2 behaviour |
|---|---|
| Quick Log In | same logic as the repo, including `PostAsync`, clipboard auto-submit and rememberable prompts. RestSharp 111.4.0 throws the same way, so defect 0 applies |
| JoinServer | new UWP path: if the user has a UWP instance it is activated and "Success" returned. Old join now calls `Process.Start` (defect 9 fixed), passing a `roblox-player:` string as arguments to `RobloxPlayerBeta.exe`. The normal path no longer waits for the launcher. Defect 10 remains |
| Launch delay | `AsyncJoin` and `AccountJoinDelay` (s) replaced by `AccountJoinDelayMS` (stored default 2500; code fallback 1200) |
| SaveAccounts | same guard (defects 3, last-account), same in-place writes (2), same scope (4) |
| Data location | `AccountData.json`, `RecentGames.json`, `AccountDumps` live in the first writable of: exe base directory, AppDomain directory, executable folder, `%LocalAppData%\Roblox Account Manager` |
| SendResponse | **defects 5 and 6 fixed**: `GetCookie`, `GetAccounts`, `GetAccountsJson`, `LaunchAccount`, `FollowUser` require a password of 6+ that matches; cookies use `==`; a null password becomes `""` (F4 fixed). `ImportCookie` still ungated (7), `SetDescription` still lacks `return` (F1). New `WebServer/UseCamelCase` |
| Crypto | unchanged: same 64-byte header, same 56-byte entropy, `CryptoHash.Hash`, `StrengthArgon.Moderate`, identical `Sodium.dll`. One importer covers both |
| Account JSON | extra field `Region` |
| Presence | still `PostAsync`; the request is now built with an account's `MakeRequest`, so it carries a cookie |
| Watcher | key spelled correctly (defect 8 fixed) |
| Client settings | defect 11 remains |
| Settings keys | added `AccountJoinDelayMS`, `HasUWPInstances`, `UWPMultiInstance`, `UseCamelCase` |

The other routes and further defects (F2, F3, F5-F16) were not compared in the binary.
