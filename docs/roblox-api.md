# Roblox web API

Researched 2026-12-27.

## Legend and sources
`confirmed` means a current client's source or a dated unauthenticated response shows it. A client's source shows what it sends, not that Roblox accepts it. `assumed` means only the 2024 C# shows it, or I kept no current evidence.

| Tag | Source (all third-party, so secondary) | Date |
|---|---|---|
| MA | https://github.com/luanmacea/MultiAlt (`src-tauri/src/api/`) | code comments up to 2026-12-21 |
| RA | https://github.com/inspectsoftware/RoALT (`src-tauri/src/roblox_api/`) | undated |
| RAF | same repo, `docs/research/fixtures/` (recorded responses) | 2026-10-24 where stamped |
| VE | https://github.com/svyixiu/Velora (`companion/server.mjs`) | undated |

C# paths are under `ref/Roblox-Account-Manager/RBX Alt Manager/`. "Cookie" means `.ROBLOSECURITY`. "CSRF" means `X-CSRF-TOKEN`.

## 1. Quick Log In
Base: `https://apis.roblox.com/auth-token-service/v1/login/`. All calls are POST JSON.

| Endpoint | Auth | Body | Success | Status | Evidence |
|---|---|---|---|---|---|
| `create` | CSRF, no cookie | `{}` | `code`, `privateKey`, `status`, `expirationTime` | confirmed | MA auth.rs:1094-1130; VE:123-147 |
| `status` | CSRF, no cookie | `{code, privateKey}` | `status`, `accountName`; VE and MA also handle the states below | confirmed | MA auth.rs:1135-1164; VE:149-166 |
| `cancel` | CSRF, no cookie | `{code}` | ignored | confirmed (one client) | VE:168-176 |
| `enterCode` | cookie, CSRF | `{code}` | C# reads `deviceInfo`, `location` | confirmed path; fields assumed | MA auth.rs:973-1004; Account.cs:813-822 |
| `validateCode` | cookie, CSRF | `{code}` | any 2xx | confirmed path | MA auth.rs:1006-1013; Account.cs:823 |
| `POST https://auth.roblox.com/v2/login` | CSRF | `{"ctype":"AuthToken","cvalue":code,"password":privateKey}` | `Set-Cookie: .ROBLOSECURITY=` | confirmed | MA auth.rs:1180-1201; VE:192-235 |

- **States:** `Created`, `UserLinked`, `Validated`, `Cancelled`. MA also treats `CodeInvalid` and `Expired` as expired (auth.rs:1144-1152).
- **a. Changes:** neither client sends `secureAuthenticationIntent` or `x-bound-auth-token` when redeeming. That does not prove Roblox never asks. https://github.com/Julli4n/roblox-bat (`src/hbaClient.ts`) is a place to check bound auth; I kept nothing from it.
- **b. Code:** the C# requires length 6 (Account.cs:815). MA strips everything but digits and requires 6 (auth.rs:968-983), yet its own test data uses `ABC123` (auth.rs:1213), which is synthetic. **Do not strip letters** until a live code shows the character set. Case sensitivity is unknown.
- **c. Errors:** MA maps `status` HTTP 400 to expired and tests the body `"CodeInvalid"` (auth.rs:1132-1138, 1237). VE expects `errors[0].message` or `message` (VE:157-163). Handle both shapes. I did not confirm which DevForum write-up states the `CodeInvalid` behaviour. Candidates, not re-read:
  - https://devforum.roblox.com/t/how-to-generate-a-roblosecurity-token-from-quick-login/3147931
  - https://devforum.roblox.com/t/generating-a-roblosecurity-token-using-the-quick-login-api/3539264
- **d. Approver cancel:** unknown. VE's creator-side cancel sends only `code`, with no cookie or `privateKey`.
- **e. Timing:** VE falls back to 5 minutes if `expirationTime` is unreadable, and reads a timestamp with no timezone as UTC (VE:108-121). That is its assumption, not Roblox's lifetime. The website's polling interval is unknown.
- **f. CSRF:** send once, take `x-csrf-token` from the 403, and retry (MA auth.rs:1056-1092). VE also retries on 400 (VE:86-91).
- **g. Cookie and challenges:** the cookie arrives in `Set-Cookie`. MA checks `rblx-challenge-id` and `rblx-challenge-type`, and names `captcha`, `twostepverification`, `forcetwostepverification` and `reauthentication` (auth.rs:310-331). Which of these appear for `AuthToken` is unknown. The app should stop and tell the user.
- **Observed limit:** `v2/login` without CSRF returned 403 `{"code":0,"message":"Token Validation Failed"}` plus a token, with `x-ratelimit-limit: 750;w=3600` (RAF `authlaunch-csrf-login-v2-nocsrf.json`).

## 2. Session, CSRF and launch

| Endpoint | Auth and body | Success and errors | Status | C# |
|---|---|---|---|---|
| CSRF: `POST auth.roblox.com/v1/authentication-ticket/` without a token | cookie, Referer | 403 with `x-csrf-token`. Tokens can differ per service, so retry on a new one (MA auth.rs:416-447) | confirmed | Account.cs:134-164 |
| `GET auth.roblox.com/v1/client-assertion/` (new since the C#) | cookie | `{clientAssertion}`. Without cookie: 401 code 9002, 1000/min | confirmed (MA auth.rs:462-489; RAF) | none |
| Ticket: `POST auth.roblox.com/v1/authentication-ticket/` | cookie, CSRF, Referer `https://www.roblox.com/`, JSON `{clientAssertion}` | header `rbx-authentication-ticket`. 403 `User is moderated`; 429; challenge headers | confirmed | Account.cs:112-132 |
| `GET users.roblox.com/v1/users/authenticated` | cookie | `{id,name,displayName}`. 401 dead cookie, 403 moderated (measured 2026-11-13), 429 try later | confirmed (MA session_check.rs) | replacement check |
| `GET www.roblox.com/my/account/json` | cookie | `UserId, Name, DisplayName, UserEmail, IsEmailVerified, AgeBracket, UserAbove13`. Can redirect to `/not-approved` | confirmed (MA auth.rs:146-214) | Account.cs:95, 833-842 |
| `GET www.roblox.com/mobileapi/userinfo` | cookie | `RobuxBalance` | assumed. Use `economy.roblox.com/v1/user/currency` (RA endpoints.rs:10) | Account.cs:236-260 |
| `POST auth.roblox.com/v1/session/refresh` | not recorded | not recorded | listed in RA endpoints.rs:29 | none |

- **Assertion:** the website's launcher (bundle served 2026-10-24) posts the `client-assertion` response, or `{}` if that call failed (RAF `authlaunch-web-launch-uri-spec.json`). MA falls back to an empty body. Whether it is mandatory is unknown.
- **Referer and Origin:** the C# sends a Brookhaven Referer. RA records that the website sends Origin `https://www.roblox.com` and Referer `https://www.roblox.com/`.
- **Cookie rotation:** MA picks up a replaced cookie from any response (auth.rs:8-9). Build this in.
- **Pacing:** MA waits at least 8 s between ticket requests (auth.rs:557). That is its choice, not a documented limit.

**Launch URI** (RAF spec, bundle served 2026-10-24; C# Account.cs:611-673):
- Order: `roblox-player:1+launchmode:play+gameinfo:<ticket>+launchtime:<ms>+placelauncherurl:<encoded>+browsertrackerid+robloxLocale+gameLocale+LaunchExp:InApp`.
- `channel` is now omitted on Windows. The C# sends an empty `channel:`.
- The launcher base is `https://www.roblox.com/Game/PlaceLauncher.ashx`. The C# uses `assetgame.roblox.com`.
- Request types: `RequestGame`, `RequestGameJob` (`gameId`), `RequestPrivateGame` (`accessCode`, `linkCode`), `RequestFollowUser` (`userId`).
- New parameters: `joinAttemptId`, `joinAttemptOrigin`.
- Share links send `linkCode` with an empty `accessCode`.

### Launch challenges

Used only when the user turned answering on. **Everything here is unverified live.** It comes from public reverse
engineering, not from Roblox, read 2026-12-28: [session-parity-kit](https://github.com/Mennogt/session-parity-kit)
(`docs/POW.en.md`, `probes/pow_full.py`, `flow/http_challenge.py`), with the puzzle routes also seen in other
community clients. Those observations are of **login**; that the launch ticket is challenged the same way is assumed.

| Step | Request and reply | Status |
|---|---|---|
| A challenged request | 403 with `rblx-challenge-id`, `rblx-challenge-type`, `rblx-challenge-metadata` (base64 JSON with `sessionId`, optionally `sharedParameters.genericChallengeId`) | assumed |
| `GET apis.roblox.com/proof-of-work-service/v1/pow-puzzle?sessionID=` | `{puzzleType: "1", artifacts}`; artifacts is JSON text or an object `{N, A, T}` | assumed |
| Solution | the decimal text of `A^(2^T) mod N` | assumed |
| `POST` the same route | `{sessionID, solution}` gives `{answerCorrect, redemptionToken}` | assumed |
| `POST apis.roblox.com/challenge/v1/continue` | `{challengeId, challengeType: "proofofwork", challengeMetadata}`, the metadata plus `redemptionToken` as JSON text; the reply names the next challenge or an empty type | assumed; the source also shows it base64-encoded elsewhere |
| Replay | the original request with the three headers, metadata base64-encoded | assumed |

Proof-of-space has no known format and is not attempted. Suigin does not ask `join-game` ahead of a launch whether it
would be challenged.

**Third-party solver** (Suigin's own contract): `POST <your https address>`, optional `Authorization: Bearer`,
`{username, cookie, pow_only: false, captcha_only: true}`; the reply is `{status}`. `success`, `ok`, `done`,
`completed`, `complete` and `nocaptcha` let the launch be tried again; `skip`, `limit`, `limitreached` and anything
else stop it. A 5xx is tried once more.

**Status report**: `POST <your https address>`, `{username, status: captcha|dead|banned|solved, captcha_type,
timestamp}`, no cookie, `User-Agent: suigin/<version>`, 10 s, one retry after a 5xx.

**OMOcaptcha** `FuncaptchaImageTask` ([docs](https://docs.omocaptcha.com/en/api/funcaptcha/overview)): the request
and reply formats are in `ram-captcha/src/omocaptcha.rs` and are not called. YesCaptcha's documentation could not be
read, so nothing was written for it.

### Why a sign-in is refused

| Endpoint | Auth | Used | Status |
|---|---|---|---|
| `GET usermoderation.roblox.com/v2/not-approved`, then `/v1/not-approved` | cookie | `punishmentTypeDescription`, `messageToUser`, `endDate` | assumed, field names too |
| `GET users.roblox.com/v1/users/{userId}` | none | `isBanned` | route confirmed, field assumed |

Missing fields are left unsaid. The cookie is not sent here while session checks go through proxies.

## 3. Account actions
All need the cookie and CSRF for writes.

| Action | Method and URL | Body | Status | C# |
|---|---|---|---|---|
| PIN state | `GET auth.roblox.com/v1/account/pin` returns `isEnabled`, `unlockedUntil` | none | confirmed (MA auth.rs:735-747; RA) | Account.cs:166-192 |
| PIN unlock | `POST auth.roblox.com/v1/account/pin/unlock` | form `pin` | confirmed (MA auth.rs:750-766) | Account.cs:194-225 |
| Sign out others | `POST auth.roblox.com/v1/logoutfromallsessionsandreauthenticate`, new cookie in `Set-Cookie` | `{}` | confirmed, see conflict (MA auth.rs:779-803) | replaces Account.cs:362-394 |
| Password | `POST auth.roblox.com/v2/user/passwords/change`, may set a new cookie | form `currentPassword`, `newPassword` | confirmed (MA auth.rs:904-938) | Account.cs:298-334 |
| Email | `POST accountsettings.roblox.com/v1/email` | form `password`, `emailAddress` | confirmed (MA auth.rs:952-964) | Account.cs:336-360 (GET at 227-234) |
| Follow privacy | `POST www.roblox.com/account/settings/follow-me-privacy`, Referer `/my/account` | form `FollowMePrivacy` = All, Followers, Following, Friends, NoOne | confirmed (MA users.rs:304-320) | Account.cs:262-296 |
| Private server invite privacy | `GET`/`PATCH accountsettings.roblox.com/v1/privacy` | `{privateServerInvitePrivacy}` | confirmed (MA users.rs:324-350) | replaces Account.cs:583-608 |
| Display name | `PATCH users.roblox.com/v1/users/{id}/display-names`; errors in `errors[0].message` | `{newDisplayName}` | confirmed (MA auth.rs:1358-1369) | Account.cs:753-763 |
| Friend request | `POST friends.roblox.com/v1/users/{id}/request-friendship`; not in the public spec | none in C# | confirmed (RA endpoints.rs:38-40) | Account.cs:741-751 |
| Block, unblock | `POST v1/users/{id}/block` and `/unblock` on the C# `AccountClient` host | none | **assumed**; verify first | Account.cs:415-433 |
| Blocked list | `GET v1/users/get-detailed-blocked-users`, returns `blockedUsers[].userId` | none | **assumed** | Account.cs:435-487 |

Password and email failures can carry challenge headers (MA auth.rs:818-888).

## 4. Users, presence and thumbnails

| Endpoint | Details | Status | C# |
|---|---|---|---|
| `POST presence.roblox.com/v1/presence/users` `{userIds}` | Needs a cookie: without one, 401 code 9002 "Authentication token is missing" (seen live 2026-12-28; older captures got 200). 200 with `userPresences[{userPresenceType,lastLocation,placeId,rootPlaceId,gameId,universeId,userId}]`. 51 ids: 400 code 3, so batch at most 50. No `lastOnline` in the response, although the C# declares it. The signed-in reply is not yet confirmed live | shape confirmed (RAF `acctinfo-presence-*`) | Classes/Presence.cs:23-75 |
| `POST users.roblox.com/v1/usernames/users` | username to id | confirmed (RA endpoints.rs:34) | `GetUserID`, used at Account.cs:399, 743 |
| `POST users.roblox.com/v1/users` `{userIds}` | names, MA batches 100 | confirmed (MA users.rs:273-289) | none |
| `GET users.roblox.com/v1/users/{id}` | profile | confirmed (RA) | Account.cs:248-258 |
| `GET thumbnails.roblox.com/v1/users/avatar-headshot?userIds=&size=&format=` | `data[{targetId,state,imageUrl}]` | confirmed (RA, VE) | ServerList.cs:322-341 |
| `POST thumbnails.roblox.com/v1/batch` | array of `{requestId,type,targetId,size,format,token?}`; `data[{errorCode,targetId,imageUrl,state}]`; C# batches 100 | assumed | Batch.cs:110-139; Avatar.cs:17-35; ServerList.cs:364-372 |
| `GET thumbnails.roblox.com/v1/assets?assetIds=…` | asset images | confirmed (RA) | Batch.cs:185-207 |
| `GET *.rbxcdn.com/…` | the picture itself, from `imageUrl`; sent without a cookie, https only, at most 2 MB | assumed (host) | Batch.cs |

## 5. Games and servers

| Endpoint | Details | Status | C# |
|---|---|---|---|
| `GET games.roblox.com/v1/games/multiget-place-details?placeIds=` | cookie in C#; `placeId`, `universeId`; C# batches 50 | assumed | Batch.cs:161-180; ServerList.cs:775-792 |
| `GET apis.roblox.com/universes/v1/places/{placeId}/universe` | place to universe | confirmed (RA) | alternative |
| `GET games.roblox.com/v1/games?universeIds=` | `data[].rootPlaceId` | confirmed (MA private_links.rs:185-200) | none |
| `GET develop.roblox.com/v1/universes/{id}/places?limit=100&cursor=` | `data[{id,name}]`, `nextPageCursor` | confirmed (RA) | ServerList.cs:814-830 |
| `GET games.roblox.com/v1/games/{placeId}/servers/Public` | see below | confirmed (RAF) | ServerList.cs:235, 352 |
| `GET games.roblox.com/v2/games/{placeId}/servers/Public` | what RA uses now | confirmed (RA, RAF) | replacement |
| `GET …/v1/games/{placeId}/servers/VIP` (cookie) | `name`, `accessCode`, `vipServerId` | assumed. RA uses `/v1/games/{id}/private-servers`; unauthenticated gives 401 code 9002 | ServerList.cs:257-275; Server.cs:15 |
| `GET games.roblox.com/v1/games/{placeId}/private-servers?limit=10&sortOrder=Asc` | the list route of the Recon notes and of RA. Not used: static evidence is no better than for `/servers/VIP`, so the route stays until one of the two is seen live | assumed | none |
| `POST games.roblox.com/v1/games/vip-servers/{universeId}` (cookie, CSRF) | `{name, expectedPrice:0}`. Free servers only; the reply is not read; never repeated except once for a new CSRF token. The 50-character name limit is assumed too | assumed (project owner) | none |
| `PATCH games.roblox.com/v1/vip-servers/{vipId}` (cookie, CSRF) | `{newJoinCode:true}`; reply `link` or `joinCode`. Old links stop working | assumed (project owner) | none |
| `POST gamejoin.roblox.com/v1/join-game-instance` | cookie; `{gameId,placeId,isTeleport?}` | confirmed (MA server_regions.rs:7-14) | Account.cs:719-739; ServerList.cs:698-758 |
| `POST gamejoin.roblox.com/v1/join-game` | cookie; `{placeId}`. Used by the beta ban check: `statusData.creatorExperienceBan` (object or `true`) and its `displayReason` | route confirmed (RA), ban fields assumed; the C# calls it for challenges only | ServerList.cs:662 |

**Server list**
- Fields: `previousPageCursor`, `nextPageCursor`, `data[{id,maxPlayers,playing,playerTokens,players,fps,friendCount}]`.
- `limit` must be 10, 25, 50 or 100.
- On 2026-10-24 v1 returned 429 with `x-ratelimit-limit: 3;w=60`, `retry-after: 5` and `x-ratelimit-reset: 50`. Wait for the reset value (RA `mod.rs:1`).
- The recorded unauthenticated v2 sample had empty `playerTokens`.
- The "best latency" variant of v2 refuses guests (code 7).

**Join responses**
- Fields: `joinScript.{MachineAddress,ServerPort,UdmuxEndpoints[].Address}`, `status`, `message`.
- Prefer the UDMUX address. `MachineAddress` can be an internal `10.x` address (MA), so the C# region lookup at ServerList.cs:712 is wrong for those.
- Status codes: 6 full, 11 gone, 12 no access (C# ServerList.cs:148-153; MA confirms 12).
- The rate limit's numbers are unknown. MA spaces calls 1.5 to 2 s and caps a batch at 12.
- The required User-Agent is unconfirmed.

**Server regions**
- The address from the join response is sent to an IP lookup service the user chooses (`https`, with `<ip>` in it).
- The original's default, `http://ip-api.com/json/<ip>` (AccountManager.cs:130), is plain `http`, so Suigin has no
  default service. No service was contacted while writing this.
- The reply is read as one JSON object, and `<name>` in the region format stands for its field `name`. **assumed**:
  the fields `city` and `countryCode` of the default format come only from the original (AccountManager.cs:126;
  ServerList.cs:728-740), and another service may name them differently.
- A 429 from the service stops the run.

Creating a private server is not offered. `POST games.roblox.com/v1/games/vip-servers/{universeId}` takes
`{name, expectedPrice}` (project owner, unconfirmed), but no source gives a way to read the price, and it can cost Robux.

## 6. Private server and share links
- **Link to access code** (assumed to still work): `GET www.roblox.com/games/{placeId}?privateServerLinkCode=` with the cookie, then read `Roblox.GameLauncher.joinPrivateGame(…)` (Account.cs:489-503, 549-581). MA also tries `/share-links?code=…&type=Server`, `/share?…` and `accessCode` patterns (private_links.rs:82-151).
- **Share link** (confirmed; not in the C#): `POST apis.roblox.com/sharelinks/v1/resolve-link` `{linkId,linkType:"Server"}` with cookie, CSRF, Origin and Referer. It returns `privateServerInviteData.{linkCode,status}` (MA private_links.rs:155-222). Without a cookie it returns 401 with a bare string body; 10000/min (RAF, 2026-10-24).
- RA also lists `apis.roblox.com/deeplinks/v2/resolve`.

## 7. Search, favourites, avatar and assets

| Item | Details | Status | C# |
|---|---|---|---|
| `games.roblox.com/v1/games/list` | old browse list | **dead** (lead's brief) | ServerList.cs:405 |
| `www.roblox.com/games/list-json?keyword=` | old search | assumed dead | ServerList.cs:407 |
| `GET apis.roblox.com/search-api/omni-search?searchQuery=&sessionId=&pageType=all` | replacement search, undocumented | confirmed (RA endpoints.rs:56-57) | replacement |
| `GET apis.roblox.com/explore-api/v1/get-sorts?sessionId=&device=computer` | replacement browse | confirmed (RA) | replacement |
| Favourites | a local `FavoriteGames.json`, not a Roblox call | n/a | ServerList.cs:487-617 |
| `GET economy.roblox.com/v2/assets/{id}/details` | `Name`, `IsForSale`, `PriceInRobux`, `ProductId`, `Creator.Id` | assumed | MissingAssetControl.cs:62-88; ServerList.cs:600 |
| `POST economy.roblox.com/v1/purchases/products/{productId}` | cookie, CSRF; `{expectedCurrency:1,expectedPrice,expectedSellerId}`; `purchased`, `errorMsg`, `title`. Spends Robux | assumed | MissingAssetControl.cs:96-123 |
| `GET avatar.roblox.com/v1/users/{id}/outfits?page=1&itemsPerPage=50` | `data[{id,name}]` | assumed | ServerList.cs:919-940 |
| `POST avatar.roblox.com/v1/avatar/set-player-avatar-type`, `set-scales`, `set-body-colors`; `v2/avatar/set-wearing-assets` | cookie, CSRF; returns `invalidAssetIds` | assumed | Account.cs:765-811 |

## 8. Gaps and conflicts
- **Sign-out-all version:** MA uses `/v1/logoutfromallsessionsandreauthenticate`, RA uses `/v2/…`. Neither is proven here.
- **Server list version:** MA uses v1, RA uses v2. Both have recorded or client evidence.
- **Remaining C# files**, searched by the lead on 2026-12-27 for `RestRequest(`, `MakeRequest(` and `RestClient(`. All `assumed`:
  - `GET avatar.roblox.com/v1/outfits/{outfitId}/details`, no cookie. Its JSON is what "wear outfit" applies (AvatarControl.cs:27, 35).
  - Block, unblock and the blocked list use the host `accountsettings.roblox.com` (AccountManager.cs:661; Account.cs:415-433).
  - `gamejoin.roblox.com` calls send the User-Agent `Roblox/WinInet` (AccountManager.cs:662).
  - The place name comes from `economy.roblox.com/v2/assets/{placeId}/details` (AccountManager.cs:1734).
  - Server shuffle uses the v1 server list with `sortOrder=Asc&limit=100` and skips full and empty servers (Utilities.cs:128).
- **Official docs:** I fetched https://create.roblox.com/docs/cloud/reference/domains/auth but kept nothing from it.

## 9. Only a live account can prove
1. The Quick Log In code's character set, case rules, lifetime and `deviceInfo`/`location` shape.
2. Error bodies for wrong, expired or reused codes, and whether the approver can cancel.
3. Whether `v2/login` with `AuthToken` raises a challenge or needs bound auth.
4. Whether the ticket works without `clientAssertion` or a binding token.
5. When the cookie rotates.
6. PIN `unlockedUntil` meaning; the password and email challenges.
7. Which sign-out-all version works.
8. Block, unblock, friend request, privacy and display-name behaviour.
9. Signed-in `playerTokens` and presence detail.
10. Join responses, rate limits and private-server access-code scraping.
11. Avatar writes and purchases.
