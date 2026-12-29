# Local API

Suigin can serve a small HTTP API to other programs on the same PC. It is off
by default.

## Turning it on

In Suigin, open Settings, Local API: turn the API on, allow the permissions you
need, and make a token. The port is 7963 unless you change it.

## Rules for every request

- The server listens on `127.0.0.1` only. There is no setting to change that.
- Send `Authorization: Bearer <token>`. A token in the address is ignored.
- `Host` must be `127.0.0.1`, `localhost` or `[::1]` with the API port.
- A request with an `Origin` header is refused, so web pages cannot use the API.
  No CORS headers are sent.
- One request per connection. Bodies are at most 64 KiB. Headers and body each
  have 10 seconds to arrive. At most 32 connections and 8 event streams.
- Secrets (cookies, private server links) go in bodies, never in the address.
- Permissions, the token and the switches are read on every request, so a change
  takes effect at once. All permissions are off by default.

## Errors

```json
{"error": {"code": "missing_scope", "message": "...", "next_step": "..."}}
```

| Status | Codes |
|---|---|
| 400 | `invalid_request` |
| 401 | `unauthorized` |
| 403 | `missing_scope`, `bad_host`, `browser_refused`, `api_off` |
| 404 | `not_found`, `no_such_account`, `no_such_group`, `client_gone` |
| 405 | `method_not_allowed` |
| 408 | `timed_out` |
| 409 | `session_expired`, `moderated`, `pin_locked`, `challenge_required`, `wrong_user`, `unsupported`, `needs_multi_instance`, `experience_ban` |
| 413 | `too_large` |
| 429 | `rate_limited` (with `Retry-After` when Roblox gives one), `too_many_streams` |
| 500, 502, 503 | `failed`, `audit_failed`, `roblox_error`, `locked` |

## Routes

`{id}` is an account ID, a UUID.

| Method and path | Permission | Body | Reply |
|---|---|---|---|
| `GET /v1/accounts` | `read_accounts` | | `{"accounts": [Account]}` |
| `GET /v1/accounts/{id}` | `read_accounts` | | `Account` |
| `PATCH /v1/accounts/{id}` | `edit_accounts` | `{"alias"?, "description"?, "group"?, "fields"?: {name: text or null}}` | `{}` |
| `POST /v1/accounts/{id}/done` | `edit_accounts`, sometimes also `launch` | `{"done": true \| false}` | `{}` |
| `POST /v1/accounts/done` | `edit_accounts`, sometimes also `launch` | `{"user_id"}` or `{"username"}` | `{"account", "done"}` |
| `POST /v1/launch` | `launch` | `{"account", "place", "job"?, "private_server"?}` | `{"queued": 1}` |
| `POST /v1/follow` | `launch` | `{"account", "user_id"}` or `{"account", "username"}` | `{"queued", "user_id"}` |
| `POST /v1/queue` | `launch` | `{"action": "pause" \| "resume" \| "cancel_all" \| "retry_failed"}` or `{"action": "cancel", "account"}` | `{}`, `{"cancelled"}` or `{"queued"}` |
| `GET /v1/status` | `read_accounts` | | `Status` |
| `GET /v1/clients` | `read_accounts` | | `{"clients": [Client]}` |
| `POST /v1/clients/close` | `launch` | `{"pid", "started"}` from the client's `process` | `{}` |
| `GET /v1/groups` | `read_accounts` | | `{"groups": [{"name", "accounts": [account ID]}]}` |
| `POST /v1/groups/launch` | `launch` | `{"group": "name"}` | `{"queued"}` |
| `GET /v1/accounts/{id}/blocked` | `account_actions` | | `{"users": [{"id", "name", "display_name"}]}` |
| `POST /v1/accounts/{id}/block` | `account_actions` | `{"user_id"}` | `{}` |
| `POST /v1/accounts/{id}/unblock` | `account_actions` | `{"user_id"}` | `{}` |
| `POST /v1/import` | `import_accounts` | `{"cookie"}` | `{"id"}` |
| `POST /v1/accounts/{id}/cookie` | `read_cookies` | | `{"cookie"}` |
| `GET /v1/events` | `read_accounts` | | server-sent events |

`done` marks an account as finished, for a program that knows its goal is
reached. An account that is signed out, restricted, asked for a security check or
failed to launch keeps the state that says why; taking the mark off such an
account succeeds and changes nothing.

A mark can make Suigin close a client, start the next account or remove the
account. So both `done` routes also need `launch` while the timed switch of the
any of the account's groups is on, removing finished accounts by itself is on,
or replacing finished accounts is on for any of its groups.
Without it the answer is 403 `missing_scope` and nothing changes, for
`"done": false` too.

### Reporting from a script

`POST /v1/accounts/done` marks the account a script is running on, without
knowing its ID. Give exactly one of `user_id` and `username`; the name is matched
without regard to case and must belong to one account, else the answer is 400.
An unknown account is 404 `no_such_account`. Sending it again is harmless.
`done` in the reply is `false` when the account keeps a state from Roblox.

Turn the API on, allow **edit accounts** (and **launch** when something acts on
the mark, as above) and make a token. The script needs that token and nothing
else; it never needs a cookie. Anyone who reads the script can use the token for
every permission that is on, so allow no more than these two.

```lua
local Players = game:GetService("Players")
local HttpService = game:GetService("HttpService")

request({
    Url = "http://127.0.0.1:7963/v1/accounts/done",
    Method = "POST",
    Headers = {
        ["Authorization"] = "Bearer " .. TOKEN,
        ["Content-Type"] = "application/json",
    },
    Body = HttpService:JSONEncode({ user_id = Players.LocalPlayer.UserId }),
})
```

`request` is the executor's own HTTP function and its name differs between
executors. This has not been tried with one.

An account known to be signed out or restricted is not launched: alone it gets
409 `session_expired` or `moderated`, and among several (a group) only it is left
out.

A `queued` of 0 means the account was already waiting; for a group, that none of
its accounts is left to start. Group names are matched exactly as listed, and go
in the body because they can hold any character. The group list holds no games or
servers. Starting several accounts at once needs multi-instance. A client can be closed once it shows in
`/v1/clients`.

`Account` is `{"id", "user_id", "username", "display_name", "alias",
"description", "group", "groups", "fields", "saved_target", "last_used"}`.
`group` is the one the account is listed under and `groups` holds all of them,
that one first. Changing `group` with `PATCH` leaves its other groups. A target is
`{"kind": "place" | "server" | "private_server" | "follow_user", ...}`; private
server codes are never included. Cookies appear only on the cookie route.

`Status` is `{"accounts", "ok", "expired", "moderated", "security_check",
"clients", "version", "uptime_secs"}`, counts only. `clients` and `uptime_secs`
are `null` from `suigin status` with the app closed.

A `Client` has `responding` (`null` without a window), `logged` (whether its log
was found; without it `connection` says nothing) and `last_error`, the last
disconnect or why it is being closed.

## Events

Each event is one `data:` line holding JSON with a `type`: `data_changed`,
`launch`, `queue_paused`, `instance`, `instance_gone`, `relaunch`, `presence`,
`health`, `account_state`, `check_progress` or `notice`. Events carry no
secrets. A comment line is sent every 15 seconds while
nothing happens. `data_changed` also stands in for events a slow reader missed,
so fetch again when you see it. The stream ends when the permission is switched
off, the token is renewed or the server stops.

## Cookie audit log

Every request for a cookie, allowed or refused, goes into the audit log
(`logs\api-audit.log` in Suigin's data folder), one line each:

```json
{"time":"2026-01-01T12:00:00Z","account":"<id or null>","client":"127.0.0.1:50000","outcome":"allowed","reason":null}
```

The cookie is never written. If the line cannot be written, the cookie is not
sent.

A refused request needs no token, so it cannot be allowed to crowd out the other
lines:

- At most 10 refused lines are written in a minute. The rest are counted in one
  line with `"reason":"more_refused"` and a `count`; its `time` and `client` are
  those of the last one counted. That line is written with the first request
  after the minute, or when the API stops. A count still in memory is lost if
  Suigin is killed.
- At 5 MB all but the newest 100 refused lines are removed. Only if the log is
  then still at least 2.5 MB is it renamed to `api-audit.old`, replacing the
  previous one. Refused requests alone never cause that.

## The original app's addresses

With "Also accept the original app's addresses" on, these work as before, with
and without the `/v2/` wrapper (`{"Success": bool, "Message": text}`):
`Running`, `favicon.ico`, `GetAccounts`, `GetAccountsJson`, `ImportCookie`,
`GetCookie`, `LaunchAccount`, `FollowUser`, `GetAlias`, `GetDescription`,
`BlockUser`, `UnblockUser`, `GetBlockedList`, `UnblockEveryone`, `SetServer`,
`SetRecommendedServer`, `GetField`, `SetField`, `RemoveField`, `SetAlias`,
`SetDescription`, `AppendDescription`. `Account` is a username or user ID. With
the switch off they are all 404.

### Differences from the original

Access:

- Every address needs the bearer token, `Running` and `favicon.ico` included.
  `Password` is ignored. There are no external connections.
- Every address except `Running` and `favicon.ico` needs a permission:
  `read_accounts` (lists, alias, description, field), `edit_accounts` (all
  changes, `SetDescription` included), `launch`, `account_actions` (block list,
  `SetServer`, `SetRecommendedServer`), `import_accounts`, `read_cookies`.
- A missing permission is 403, not 401.
- Anything that changes state or carries a secret must be `POST`. Only
  `Running`, `favicon.ico`, `GetAccounts`, `GetAccountsJson`, `GetAlias`,
  `GetDescription`, `GetField` and `GetBlockedList` also take `GET`.

Parameters:

- `ImportCookie` takes the cookie as the body. A `Cookie` parameter is refused,
  here and on every other old address.
- `LaunchAccount` with `JoinVIP=true` takes the private server link as the body,
  not as `JobId`.
- A missing parameter is 400 (the original answered 404).

Removed:

- `GetCSRFToken` (it returned a secret nobody needs).
- `SetAvatar` (Suigin has no engine method for it).

Replies:

- Errors carry Suigin's wording. `Invalid Account`, `Invalid PlaceId`, `true` and
  `false` are kept outside `/v2/`.
- `GetAccountsJson` always has `"Cookie": null` and `"CSRFToken": null`;
  `IncludeCookies` is ignored. `LastUsed` is seconds since 1970 in UTC (the
  original counted local time), 0 if never.
- `GetAccounts` with no match is an empty reply (the original crashed).
- The original checked the account's session before every account address. Now
  only the addresses that call Roblox fail when it has expired.
- `LaunchAccount` and `FollowUser` answer once the launch is queued. Watch
  `/v1/events` for the result.
- `BlockUser` and `UnblockUser` reply `{}`, not Roblox's reply. `GetBlockedList`
  replies `{"blockedUsers": [{"userId", "name", "displayName"}]}`.
- `UnblockEveryone` stops at the first failure; it does not wait and retry.
- `SetServer` replies `Success` or `Failed: <reason>`, not Roblox's reply.
- `SetRecommendedServer` needs `PlaceId`, asks Roblox for the servers with the
  fewest players, tries up to 10 with room, and reports failure as failure.
- `SetAlias` and `SetDescription` refuse text longer than Suigin allows.
