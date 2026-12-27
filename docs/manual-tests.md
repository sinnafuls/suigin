# Manual tests against live Roblox

Everything here is `UNVERIFIED LIVE`: the automated tests use a mock server and a
stub client, so only a person with real accounts can prove it. Quick Log In comes
first because it is the crash this project set out to fix.

**Before you start**

- Use accounts you can afford to lose, above all for tests 7 to 10.
- Keep a copy of your `AccountData.json` somewhere else.
- Build with `cargo run --release -p ram-app`.
- Never send anyone a cookie, password, login code, private server link, or
  `vault.ram`. Screenshots of an account list show usernames.

**Reporting.** Give the test number, pass or fail, the exact message shown, and
the Roblox version folder name (`%LOCALAPPDATA%\Roblox\Versions\version-...`).
Read log lines before you share them. The logs are in `%LOCALAPPDATA%\suigin\logs`.

## Ready to run

### 1. Import

1. Note the size, date and SHA-256 of `AccountData.json`
   (`Get-FileHash AccountData.json`).
2. Import it. Compare the preview with what you expect, then finish.
3. Pass: every account is listed, and size, date and hash are unchanged.
4. Restart the app. Pass: the accounts are still there.

### 2. Quick Log In: approve another device

1. Copy any unrelated 6-character text, such as `abc123`.
2. Right-click a signed-in account and choose Quick Log In. Pass: the text may be
   filled in, but nothing is looked up until you press **Look up code**.
3. Press it. Pass: a message says what is wrong and what to do, the dialog stays
   open, and the app does not crash. Write down the message.
4. On another device, open Roblox's sign-in page, choose to sign in with another
   device, and enter its code in the app. Pass: device and location are shown.
   Write down whether either says "Roblox did not say".
5. Press **Decline**. Pass: the other device is not signed in.
6. Repeat with a new code and press **Approve**. Pass: that device is signed in as
   the right account.
7. Use the same code again, and later one that has expired. Pass: a clear message
   each time.
8. Note whether real codes contain letters, and whether the wrong case works.

### 3. Quick Log In: add an account

1. Choose Add account and get a code. Pass: a code and a countdown appear.
2. Enter it on a device that is signed in to Roblox, and approve. Pass: the
   account is added, and is still signed in after a restart.
3. Repeat, but cancel on the other device. Then repeat and let the code expire.
   Pass: the app says which of the two happened.
4. If Roblox asks for a security check, write down the message. The app must stop
   and tell you.

### 4. Launch one account

1. Close Roblox completely, including its tray icon.
2. Launch an account into a public game. Pass: Roblox opens as that account, in
   that game.
3. Repeat with a server ID, a private server link, and by following a user.
4. If you use a bootstrapper such as Bloxstrap, repeat step 2 with that setting on.

### 5. Expired session

1. Sign a test account out of all sessions on the Roblox website.
2. Check its session in the app. Pass: it shows as expired and offers to sign in
   again. Other accounts are not affected.

### 6. FPS cap

1. Launch an account with a cap of 30. Check the frame rate with Shift+F5.
2. Close it, then launch one without a cap. Pass: the old frame rate is back.
   Known risk: the capped client may write its setting back when it closes.

### 7. Several clients at once

Read the risk notice first. A 2025 DevForum post calls this an exploit that Roblox
does not ban for, and says that can change. We have not confirmed that its author
is Roblox staff.

1. Close every Roblox process, including the tray icon. Check in Task Manager that
   no `RobloxPlayerBeta.exe` is left.
2. With the setting **off**, start one client from the app and a second from the
   Roblox website. The first should close. If both stay open, stop: the rest of
   this test proves nothing on this build.
3. Close Roblox again, turn the setting on, and choose the first method.
4. Launch two accounts into public games. Pass: both stay in game for 30 minutes.
5. Teleport each client once. Write down any error 773.
6. Repeat steps 3 to 5 for the other two methods, closing Roblox before each.
7. Repeat after a Roblox update.

### 8. Holding the client cookie file

Only if test 7 showed error 773.

1. Close Roblox, turn on **Hold the client cookie file open**, and repeat the
   teleports. Pass: no 773.
2. Turn it off, start Roblox from the website, and check that you can sign in and
   that it remembers you.

## Waiting for screens that are being built

The steps will be completed when the screens are merged.

| # | Test | What has to be proven |
|---|---|---|
| 9 | Browser sign-in | Password sign-in, two-step code, security check, and Google or Apple sign-in complete, and the account is added |
| 10 | Account tools | Password, email, PIN, display name, follow privacy, friend request, block and outfits each change what they say. Several endpoints are assumed |
| 11 | Dashboard | Joining, in game, disconnected, home screen and crash are told apart on the current client |
| 12 | Auto-relaunch | A lost client comes back, and stops after the set number of attempts |
| 13 | Games and servers | Search, server list, private servers and finding a player return real data. The private server endpoint is assumed |
| 14 | Pictures | Faces and game icons load. The picture host is assumed |
| 15 | Local API and `suigin` | A launch through each works while the app is open, and through `suigin` while it is closed |
| 16 | Notifications | A Windows toast and a Discord message arrive for a disconnect |
| 17 | Updates | An installed and a portable copy update from one signed release to the next. Needs the owner's signing key |
