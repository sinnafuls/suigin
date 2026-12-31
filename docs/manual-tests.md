# Manual tests against live Roblox

Everything here is `UNVERIFIED LIVE`: the automated tests use a mock server and a
stub client, so only a person with real accounts can prove it. Quick Log In comes
first because it is the crash this project set out to fix.

**Before you start**

- Use accounts you can afford to lose, above all for tests 7 to 10.
- Keep a copy of your `AccountData.json` somewhere else.
- Build with `cargo build --release --workspace`, then run
  `target\release\suigin-app.exe`. Building `ram-app` alone leaves out the browser
  helper that tests 9 and 10 need.
- Never send anyone a cookie, password, login code, private server link, or
  `vault.ram`. Screenshots of an account list show usernames.

**Reporting.** Give the test number, pass or fail, the exact message shown, and
the Roblox version folder name (`%LOCALAPPDATA%\Roblox\Versions\version-...`).
Read log lines before you share them. The logs are in `%LOCALAPPDATA%\suigin\logs`.

## Ready to run

### 1. Import

1. Note the size, date and SHA-256 of `AccountData.json`
   (`Get-FileHash AccountData.json`).
2. Choose Add account, **Import from the original app…**, pick the file and press
   **Show what is in it**. Compare the list with what you expect, then import.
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

1. Choose Add account, **With Quick Log In**. Pass: a code and a countdown appear.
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
3. Repeat with a server ID and a private server link in the Server field, then with
   **Launch to** set to Follow user and a user ID or profile link.
4. If you use a bootstrapper such as Bloxstrap, set **Start through** in
   Settings, Launching to Registered handler and repeat step 2.

### 5. Expired session

1. Sign a test account out of all sessions on the Roblox website.
2. Right-click it and choose **Check sign-in**. Pass: its Sign-in column says
   Expired, and **Sign in again with a cookie** or **with a browser** in the same
   menu brings it back. Other accounts are not affected.

### 6. FPS cap

1. Set Settings, Launching, **Frame rate cap** to 30 and launch an account.
   Check the frame rate with Shift+F5.
2. Close it, turn the cap off, then launch again. Pass: the old frame rate is back,
   also when the capped client wrote its setting back as it closed.

### 7. Several clients at once

Read the risk notice first. A 2025 DevForum post calls this an exploit that Roblox
does not ban for, and says that can change. We have not confirmed that its author
is Roblox staff.

1. Close every Roblox process, including the tray icon. Check in Task Manager that
   no `RobloxPlayerBeta.exe` is left.
2. With the setting **off**, start one client from the app and a second from the
   Roblox website. The first should close. If both stay open, stop: the rest of
   this test proves nothing on this build.
3. Close Roblox again. In Settings, Multi-instance, turn on **Allow several Roblox
   clients at once** and choose the method **Event name**.
4. Launch two accounts into public games. Pass: both stay in game for 30 minutes.
5. Teleport each client once. Write down any error 773.
6. Repeat steps 3 to 5 for **Mutex name** and **Both**, closing Roblox before each.
7. Repeat after a Roblox update.

### 8. Holding the client cookie file

Only if test 7 showed error 773.

1. Close Roblox, turn on **Hold the client cookie file open** in Settings,
   Multi-instance, and repeat the teleports. Pass: no 773.
2. Turn it off, start Roblox from the website, and check that you can sign in and
   that it remembers you.

### 9. Browser sign-in

1. Choose Add account, **With a browser…**, then **Open the sign-in window**. Sign in
   with a username and password, and with a two-step code if the account has one.
   Pass: the window closes and the account is added.
2. If Roblox shows a security check, complete it yourself in that window. Pass: the
   sign-in carries on.
3. Repeat with an account that signs in through Google or Apple, if you have one.
4. Right-click the account and choose **Open browser**. Pass: Roblox opens signed in
   as that account.

### 10. Account tools

Right-click a test account and choose **Account tools**. Several of these endpoints
are assumed, so check each result on the Roblox website.

1. Change the display name and who can follow the account into games.
2. Send a friend request to another of your accounts. Block it, find it under
   **Blocked users**, and unblock it.
3. Wear another outfit. If the account has a PIN, unlock it.
4. Change the email, then the password. Pass: the account still works in the app
   after a restart.
5. Sign out other sessions. Pass: another device is signed out and the app is not.

### 11. Running page

Launch an account and watch its State on the Running page.

1. Pass: it goes from Joining to In game.
2. Disconnect the PC from the internet until Roblox shows its error. Pass:
   Disconnected.
3. Leave a game to the Roblox home screen. Pass: At home screen.
4. End `RobloxPlayerBeta.exe` in Task Manager. Pass: it is reported as a crash.
   Closing the window normally is not.

### 12. Relaunch after a disconnect

1. In the account's **Launch rules**, turn on Relaunch and set Attempts to 2. Save.
2. Launch it, and once it is in game end it in Task Manager. Pass: it comes back
   after the wait.
3. End it again each time it returns. Pass: after two attempts the Running page says
   it gave up.
4. Launch it again and close its window normally. Pass: it stays closed.

### 13. Games and servers

1. On the Games page, choose who is joining and search for a game by name. Pass: real
   games are listed.
2. Open **Servers** and join one. Then try **Join fewest players**.
3. Open **Private servers** for a game where the account has one, and join it. This
   endpoint is assumed.
4. In **Find a player**, look for another of your accounts that is in a public server
   of that game. Pass: its server is found.

### 14. Pictures

1. With **Show pictures** on in Settings, General, look at Accounts and Games. Pass:
   faces and game icons load. The host they come from is assumed.

### 15. Local API and `suigin`

1. In Settings, Local API, turn the API on, allow **List accounts** and
   **Start games**, and copy the token.
2. In a terminal, set `SUIGIN_API_TOKEN` and run
   `target\release\suigin.exe launch <account> --place <id>`. Pass: the app launches it.
3. Send `POST /v1/launch` as [local-api.md](local-api.md) describes. Pass: the same.
4. Close the app and repeat step 2. Pass: it launches without the app.

### 16. Notifications

1. In Settings, Notifications, turn on **Windows notifications**, and save a
   Discord webhook, which turns on **Discord messages**.
2. Launch an account and end it in Task Manager. Pass: a Windows notification and a
   Discord message arrive, once each.

### 18. Launch links

The link format is assumed from Roblox's deep link page.

1. Enter a public game in the launch bar, right-click an account and choose **Copy**,
   **Launch link**. Press Win+R, paste and press Enter. Pass: Roblox opens that game,
   as whichever account the client is signed in to.
2. Repeat with a server ID in the Server field. Pass: you join that server.
3. Repeat with a private server link that contains `privateServerLinkCode`, signed in
   to an account that may join it. Pass: you join the private server, and the
   clipboard is empty after a minute.

### 19. Open browser at a page

1. Select two accounts, right-click and choose **Open browser at…**. Enter the ID of a
   group neither is in. Pass: two windows open on that group, each signed in as its
   account, and neither has joined.
2. Press the join button in one window. Pass: only that account joins.

### 20. Automatic cookie refresh

**Use a spare account.** This signs it out everywhere else and may lose the
sign-in.

1. Use a spare account that was neither used nor renewed for more than 20 days,
   for example one imported from a long-unused `AccountData.json`. Sign it in on
   another device or browser too, and keep no client of it running. Turn **Auto
   renew** off, in the account details, for every other account.
2. In Settings, General, turn on **Renew old sign-ins by itself** and accept the
   notice. Keep the app open and unlocked for about 6 minutes.
3. Pass: **Check** shows the sign-in as healthy, a launch works and the other
   device is signed out. Restart the app and check again.

### 21. A window that stops responding

1. In Settings, Watcher, turn on **Its window stops responding**, and relaunch on
   the account. Launch it.
2. Suspend `RobloxPlayerBeta.exe` in Resource Monitor. Pass: Running shows **Not
   responding**, and after about 30 s the client closes and is relaunched once.
3. Put the PC to sleep for a few minutes with a healthy client, then wake it.
   Pass: nothing is closed.

### 22. A client that never joins

1. Turn on **It has not joined a game after** at 60 seconds and launch an account
   into a game it cannot enter, such as a full or private one. Pass: it is closed
   about a minute later.
2. Launch into a public game. Pass: it stays. This checks that the log still
   shows the join.

### 23. Full memory

1. With two clients running, set **The PC's memory is this full** below what Task
   Manager shows. Pass: the bigger client closes, with a notice that names the
   account, and the next one no sooner than the wait.

### 24. Timed restart, close and minimise

1. In an account's **Launch rules**, set Restart to every 1 hour and leave
   Relaunch off. Launch it and wait. Pass: it closes and joins the same game.
2. Pause the queue before it is next due. Pass: it stays open until you resume.
3. Turn on **Close clients after a time** at 2 minutes. Pass: it closes and stays
   closed.
4. Set **Minimise all clients every** to 30 seconds. Pass: the window is
   minimised.

### 25. Status line

1. Look at the window title on the taskbar and, with **Minimise to tray** on, the
   icon's tooltip. Pass: both show clients running and accounts ok, and change
   when a client starts.
2. Run `suigin status` with the app open and closed. Pass: the same account
   counts, and clients and uptime only while it is open.
3. With the app open, start it again. Pass: the first window comes to the front.

### 26. Place list

1. On Schedules, paste two place IDs, a game link and a nonsense word, and add.
   Pass: three places are listed and the word is reported.
2. Press **Start**, then **Done** on that place, then **Start** again. Pass: the
   first start joins the first place and the second joins the next.
3. Restart Suigin. Pass: the marks and the next place are as before.

### 27. Timed switch

1. With two spare accounts in one group and a saved game on each, launch one and
   turn the group's switch on at 1 hour. Pass: after an hour its client closes
   and the other account joins, once. It is not relaunched.
2. Press **Switch now**. Pass: the same, at once.
3. Pause the queue and press it again. Pass: nothing closes.
4. Kick the running account from a game you own. Pass: the switch turns off,
   says why, and starts no other account. Reason codes 268, 524 and 600 also
   do this; they are read from the log and only 267 can be tried safely.

### 28. Completion webhook

1. In Settings, Notifications, save an `https` address that records requests, and
   press **Send a test**. Pass: one POST arrives.
2. Turn on **Hide usernames** and mark an account as done. Pass: the POST has
   `account_done`, the IDs and no username.
3. Save an address on your own network. Pass: the test fails and nothing arrives.
4. Save a Discord webhook and press its **Send a test**. Pass: one message.

### 29. Join code

1. In Games, open **Private servers** with an account that owns one, press
   **New code** and confirm. Pass: the old link no longer works, and the new one
   is on the clipboard if Roblox sent it. The endpoint and `vipServerId` are
   assumed; if there is no **New code** button, the ID was not in the reply.

### 30. Finished accounts and launch spacing

1. Mark a spare account as done and choose **Remove finished accounts…**. Pass:
   it is named, goes after you confirm, and the newest backup still has it.
2. In Settings, Launching, set the time between launches of one account to 2
   minutes, launch, close the client and launch again. Pass: it says it waits,
   and starts after the time.

### 31. Window size and grid

1. In Settings, Windows, give new windows one size and launch two accounts. Pass:
   each window takes the size once, after it appears, and you can then resize it.
2. Save a position for one account and launch it again. Pass: the saved position
   wins.
3. Set windows in a row, a gap and the order by name, then **Arrange windows**.
   Try it on a monitor scaled above 100 %.

### 32. Username in the window title

1. Turn it on. Pass: each title ends in the username within a scan, and Roblox
   does not change it back.
2. Turn on **Hide usernames**. Pass: the alias, or nothing.
3. Set **Close a client unless its title is** to `Roblox`. Pass: nothing closes.
4. Turn the title setting off. Pass: the old title is back.

### 33. Global hotkeys

1. Turn them on. With a client in front, press Ctrl+Alt+R. Pass: that client
   closes. With another program in front, nothing happens.
2. Press Ctrl+Alt+Q. Pass: the windows are arranged.
3. Give a group Ctrl+Alt+R. Pass: Settings, Windows and a notice say so.

### 34. Processor limit and mute

1. Limit processors to 2 and launch two accounts. Pass: Task Manager shows each
   client busy on different processors.
2. Turn on **Mute clients**. Pass: only Roblox is muted in the volume mixer.
3. Unmute one in the mixer. Pass: it stays unmuted.
4. Turn mute off. Pass: both have sound, also a client launched afterwards.

### 35. Status post

1. Save a webhook and set a status post every 1 minute. Pass: one arrives after
   about two minutes, with counts and no names, and no more until something
   changes.
2. Remove the webhook's channel. Pass: one notice, not one per attempt.

### 36. About: this PC and the error report

1. Open Settings, About. Pass: the processor, memory, build and graphics card are
   right, and **Copy** copies them.
2. Open **Error report…** after a failed launch. Read it: no names, addresses,
   IDs or codes. Copy and Save give the same text.

### 37. Second start and frame rate cap

1. Start Suigin twice, also while it is in the tray. Pass: the first window comes
   to the front.
2. Start a copy from another folder while it runs. Pass: it says the account file
   is in use.
3. With a cap set, launch, change nothing and close the client. Pass: within a
   scan `FramerateCap` in `GlobalBasicSettings_13.xml` is your old value.

### 38. Server regions

1. In Settings, General, turn on **Show where servers are** and enter an `https`
   lookup address with `<ip>` that you trust.
2. On Games, open a game's servers and press **Show regions**. Pass: rows fill
   in with places that fit the servers' ping. Note which reply fields the service
   uses, and fix the region format if a row shows `?`.
3. Note whether Roblox limits the probes, and after how many. Pass: the page says
   it stopped.
4. Join one of the servers. Pass: the probe did not get in the way.

### 39. Username and password lines

1. Use only your own test accounts. Paste two `username:password` lines into
   Add account, Paste cookies, and press **Sign in**. Pass: the list says how each
   line was read, shows no password and opens nothing.
2. Press **Start**. Pass: one window opens with both fields filled, and nothing is
   sent until you press Log in. The field names (`login-username`,
   `login-password`) are unverified: if the fields stay empty, the dialog says to
   type them.
3. Pass: Roblox accepts the filled form as if you had typed it.
4. Close the second window. Pass: the list stops and waits for you.

### 40. A free private server

1. On Games, open a game whose private servers are free, choose your account and
   the Private servers tab, and press **Create free server**. Pass: the dialog
   names the account and game and says Free (0 Robux).
2. Press Create. Pass: one server appears after the reload, with **New code**.
   Note its price on the website: 0. Note also whether the list itself loads, and
   if not, whether `/v1/games/{placeId}/private-servers` does.
3. Try a game that charges. Pass: an error, no Robux spent, and no paid offer.

### 41. Automatic removal of finished accounts

1. With a test account playing, turn on Schedules, **Remove them by itself**,
   accept the notice and mark the account as done. Pass: its client closes, then
   the account goes, and Settings, Backups holds a backup that has it.

### 42. Suspend after launch

1. In Settings, Launching, turn on **Suspend a client after launch** with 10
   seconds and launch. Pass: the window freezes, goes on after 10 seconds and
   joins; the watcher does not close it.
2. Try 30 seconds. Note whether Roblox reports an error or ignores the FPS cap.
3. Close the frozen window by hand. Pass: no error from Suigin.

### 43. Multi-instance helper

1. With multi-instance on, choose your helper under Settings, Multi-instance.
   Pass: one notice while it is not running, and **Start helper** starts it.
2. Start the helper yourself from the same file. Pass: it is shown as running.
   A helper that hands over to another file is shown as not running: note it.

### 44. Experience ban check

1. Turn on **Check for experience bans** and launch an account into a game that
   banned it. Pass: the launch fails with the creator's reason, and the account
   is not marked as restricted.
2. Launch an account with no ban. Pass: it joins as usual. Note the reply fields
   if a ban is missed.
### 45. Script host folders

1. With a script host of your own and test accounts only, open Settings, Scripts, press **Look for hosts**. Pass: the
   folders and program shown are the host's real ones. Note the layout if they are not (try **Another folder**).
2. Approve it, turn on **Heartbeat** and **Stats writer**, and save. Pass: `suigin-heartbeat.lua` and
   `suigin-stats.lua` appear in its autoexec folder, and your own scripts are untouched.
3. Press **Remove**. Pass: only Suigin's files are gone.

### 46. Heartbeat and stats

1. Join a game with the scripts in place. Pass: within a minute Running says `Heartbeat: fresh`, and Last results says
   the stats are fresh. Note what the stats file holds for that game.
2. Teleport to another place. Pass: it goes back to fresh.
3. Disconnect the network. Pass: the heartbeat turns stale after about two minutes and the client is not closed for it.

### 47. Starting and restarting the host

1. Press **Start** with the host closed, then again. Pass: it opens once.
2. Press **Restart** and confirm. Pass: only that program is ended, not another `app.exe` or `tauri-app.exe`. Note what
   happens to attached clients.

### 48. Goals

1. Give a test group a goal the account already passes, with a timed switch on and two accounts. Pass: the first is
   marked done, its client closes and the second starts. One completion message arrives if a webhook is set.
2. Repeat with no other account left. Pass: the client stays and one notice says so.

### 49. Remote loaders

1. Enter the address of a harmless script you host. Pass: the notice shows that address; no file before you accept.
2. Accept, save and join. Pass: the script ran. Change the address. Pass: the file is removed until you accept again.

### 50. Checks with answering off

1. Leave Settings, Captcha off and launch a test account that Roblox challenges. Pass: the account says
   **Security check**, its group's schedule stops, one notice offers its browser, and nothing else is sent.

### 51. The browser window for a check

1. From that notice open the browser and see whether Roblox shows the check there. Note the page that does.
2. Complete it, close the window and launch again. Pass: it joins and the state clears.

### 52. The notices

1. Press **Turn on** for answering and read the notice; keep it off. Pass: nothing changes.
2. Accept it, then the solver's. Restart. Pass: both stayed on. Restore a backup. Pass: both are off.

### 53. Proof-of-work

1. With answering on, launch a challenged test account. Note the challenge type, `T`, the time taken and whether it
   joins. Pass: it joins, or stops as in test 50. Never a loop of requests.

### 54. Cancelling a puzzle

1. Cancel the launch while a puzzle is being solved. Pass: the processor is idle again within a second.

### 55. An unanswered captcha

1. With no solver, meet a captcha. Pass: it stops as in test 50.

### 56. Third-party solver

1. With a solver **you run** and a test account only, save its address and turn it on. Pass: it receives the
   username and cookie once per captcha, and the launch goes on only after a success status.
2. Answer `limit` and then stop the solver. Pass: a notice says which, and the account stops.

### 57. Refused addresses

1. Save `http://example.com` as the solver address. Pass: Save stays unavailable.
2. Save `https://127.0.0.1/` and meet a captcha. Pass: nothing arrives there.

### 58. Status report

1. Save a report address of your own with answering on. Pass: `captcha` and `solved` arrive, without a cookie.
2. Stop the receiver and launch. Pass: the launch is not delayed or failed by it.

### 59. Secrets stay secret

1. After tests 53 to 58, search the logs for your solver address, its token and the start of the cookie. Pass: none.

### 65. Remote: long-poll

Against a test server of your own, with made-up accounts: save a token, turn the channel on, send `get_status`. The
server sees a heartbeat every 18 s and gets one result. Send the same id again: `ignored`.

### 66. Remote: WebSocket and Socket.IO

The same over each, over `wss://` with a real certificate. A wrong token shows "Stopped" and is not retried.

### 67. Remote: reconnecting

Stop the server. The page says it is trying again, then stops after ten tries. **Reconnect** works.

### 68. Remote: permissions and logs

With no permission, `get_cookies` and `post_settings` fail. Read both remote logs: no token or cookie.

### 69. Remote: restart and cancel

In a virtual machine. `restart_pc` with Power on shows Windows' warning and the app's notice; **Cancel it** stops it.

### 70. Service: install and uninstall

In a virtual machine. Install from the page as an administrator. A standard user cannot read `token.bin` or open the
pipe. Restart Windows: the service runs. Uninstall: service, token and settings are gone.

### 71. Service: start and stop the app

`suigin-service start-app` and `stop-app` from an administrator's terminal: the app appears on the signed-in desktop,
not elevated, and closes cleanly. With another user signed in, starting is refused.

### 72. Service: recovery

End the service process in Task Manager. Windows starts it again after 5 s.

### 73. Service: UAC

In a virtual machine only. `uac-never-notify`, restart, check; `uac-restore` and, separately, `uninstall` put the
values back.

### 74. Service: after an update

Update Suigin, then uninstall and install the service again. It starts the updated app.

### 75. FPS unlocker

With an unlocker you trust: accept the notice, choose its folder, type its name and launch a test account. Pass: it
starts once, from that folder, within 30 s. Close it: it stays closed until all clients are closed and one is launched
again. Type a wrong name: one warning, and nothing starts. Turn it off: it keeps running.

### 76. Window buttons

With a live client, turn **Hide minimise and maximise buttons** on. Pass: both go within one scan, and arranging still
works. Enter and leave full screen: they stay hidden. Turn it off: both come back. Check the Store build too.

### 77. An account left out, and a hung client

1. Leave one account out of the rules, set **There are more clients than** to 1 and launch two. Pass: only the other one is closed.
2. With **Its window stops responding** on, suspend a live client with Process Explorer. Note whether Windows
   reports it as not responding. Pass: it is closed after the limit; the account left out is not.
3. Turn the memory check on with one account left out. Pass: only the other client is read.

### 78. Error reports

1. Save an address of your own and a token, accept the notice and cause a warning. Pass: within 30 s one JSON post
   arrives with the bearer token, holding no name, cookie, password or path.
2. Stop the receiver. Pass: at most four tries for that batch, and the app stays responsive.
3. Turn it off. Pass: nothing more arrives.

### 79. PC details

Compare Mainboard and First disk in Settings, About with Device Manager. Pass: they match, and **Copy** holds them.

### 80. Server pools

Add a pool with a public place and a private server link. Give a group **Round-robin** and launch it with two
accounts. Pass: one joins each, the link is never shown, and a share link works.

### 81. Assigned servers

Set the group to **Assigned**, give each account a server and launch the group. Pass: each account joins the server
chosen for it; one without a choice joins its own game.

### 82. A script reports done

With rotation and a done group set and the API allowed to edit and launch, run the example of
[local-api.md](local-api.md) in the game. Pass: within a few seconds that client closes, the next account joins the
same server in the same window position, and the finished one is in the done group.

### 83. Replacements from another group

In a group with **Replace finished accounts** on, choose a second group in **Replacements come from** and mark a
running account as done. Pass: an account of the second group takes its server and window and is now in both.

### 84. Rotation without multi-instance

With multi-instance off, mark the running account while nothing else is open, then again with another client open.
Pass: the first is replaced; the second waits and says so once.

### 85. A kicked account is left alone

Get one client kicked, then mark its account done. Pass: its client stays open and nothing is started for it.

### 86. Rejoin after a refused sign-in

UNVERIFIED LIVE. With Rejoin on for a group and multi-instance on, launch enough spare accounts with the delay at its
shortest that Roblox refuses a sign-in (HTTP 429, "too many sign-ins"), and leave the refused client alone. Pass: a
notice says so, the account is launched again after about a minute, and later launches are a minute apart. Then close
a healthy client by hand. Pass: it is not rejoined.

### 87. Opening a 1.1.0 account file with sessions

With version 1.1.0 and a test data folder, save two sessions, one named like an existing group that holds other
accounts, each with its own games, window positions and a hotkey. Open the file with this version. Pass: each session
is a group of its name (the second one `Name 2`) with the same accounts, games, windows and hotkey, and launching it
does what the session did. No other account is in those groups.

### 88. Fit to screen

UNVERIFIED LIVE. In Groups, turn on **Fit to screen** for a group and launch it. Pass: when all clients are in game
their windows are square, go from left to right and then down, and do not overlap. Try 1, 3 and 6 windows per row, and
a monitor scaled above 100 %. Note the smallest window Roblox accepts: below it the windows overlap. With **Automatic**,
close one: the others grow. Drag one: it stays.

### 89. Privacy cleanup before a launch

UNVERIFIED LIVE, as are 90 to 94. Use a spare Windows user or PC and a throwaway account. Do not share either file: they
can hold a sign-in.

1. Close Roblox and its tray icon. Note the size of `RobloxCookies.dat` in `%LOCALAPPDATA%\Roblox\LocalStorage`, and which
   key names `appStorage.json` has.
2. In Settings, Privacy, turn on **Clean accounts out of Roblox's files** and press **Clean now**. Pass: the cookie file
   is 0 bytes, `Username`, `UserId` and keys with a user ID are gone, and the other keys are still there.
3. Launch an account. Pass: it signs in and plays, and the client's own settings (volume, graphics) are unchanged.

### 90. Privacy cleanup after the last client

1. With the cleanup on, run two accounts and close one. Pass: Privacy says it is pending, and neither file changes.
2. Close the other. Pass: within a few scans both files are clean.
3. Repeat with Roblox's tray icon running. Pass: Suigin asks you to quit it, once, and cleans after you did.
4. Turn on **Close Roblox's tray process for it** and repeat. Pass: the icon goes and the files are clean. With a client
   open, the tray icon stays.

### 91. Resetting the install IDs

Turn on **Also reset Roblox's install IDs** and launch twice, closing the client in between. Pass: the four IDs differ
each time and the account still signs in. Note any extra security check.

### 92. Privacy cleanup with the cookie file held

Turn on **Hold the client cookie file open** as well and repeat test 89. Pass: the file is emptied, and a client started
afterwards still cannot write to it.

### 93. A cleanup that cannot finish

Open `appStorage.json` in a program that locks it and press **Clean now**. Pass: the page says it was not cleaned, the
file is unchanged, and a launch still goes ahead.

### 94. Browser profiles

1. Sign in to account A, then to B, with a browser. Pass: B's window does not start signed in as A.
2. Turn on **Empty browser for each sign-in** and repeat. Pass: the same, and no `temporary-` folder stays in
   `%LOCALAPPDATA%\suigin\browser`. Note whether Roblox shows its security check more often.
3. Turn on **Clear an account's browser when its window closes**, open the browser of A and close it. Pass: A's folder is
   gone and B's is untouched.
4. Choose **Open a temporary browser** for an account. Pass: it is signed in, and nothing stays after closing it.

### 95. Settings search

1. Type `fps` above the settings tabs and choose **Frame rate cap**. Pass: Launching opens at that row, outlined for a
   moment. Check the outline in a light and a dark theme.
2. Press Ctrl+K, type `mute` and choose **Settings: Mute clients**. Pass: the same for that row.

### 96. MCP adapter

UNVERIFIED with a real MCP client. Set one up as in [cli.md](cli.md).

1. Allow only **List accounts**. Pass: listing works, and launching reports `missing_scope`.
2. Allow **Start games**. Launch a test account, list the clients and close that one. Pass: only that client closes.
3. Close Suigin and ask for the status. Pass: a plain error that says how to turn the local API on.

### 97. Arranging one group

1. Launch one account from a group and one on its own. Press **Arrange now** on the group. Pass: only the first window
   moves. **Arrange windows** on the Running page moves both.
2. Turn on **Arrange after launch** and launch the group. Pass: its windows are tiled once, and one you move afterwards
   stays. With **Fit to screen** on, that applies instead.

### 98. A client of your choice

1. In Settings, Launching, accept the notice and choose a `RobloxPlayerBeta.exe`. Launch, and check the path of the
   process in Task Manager.
2. Rename that file and launch again. Pass: one warning, and the installed client starts.
3. Choose one on a mapped network drive. Pass: it is refused.

### 99. A server for the group

UNVERIFIED LIVE. Set a group to **Best fit** on a busy game and launch three accounts. Pass: all join one server. Repeat
with a region, with region lookup on.

### 100. Protected account

1. Protect an account in a group with rejoin on, launch the group and end that client. Pass: it is not rejoined; another one is.
2. Press Ctrl+A. Pass: it is not selected. Press **Close all**. Pass: its client stays open.

### 101. Activity history

1. Launch, leave a game, end a client in Task Manager and run a sign-in check. Pass: each shows under Running, History,
   with the right reason and time.
2. Restart Suigin. Pass: the entries are still there. Clear them. Pass: they stay gone after another restart.

### 102. Editing several accounts

Select three accounts and set a processor limit and mute. Pass: only those two change, and running clients follow.

### 103. Export and import

1. Export two accounts with sign-ins. Import the file under another Windows user or on another PC. Pass: both work there.
2. Type a wrong password. Pass: it is refused and nothing is added.

### 104. A refused sign-in

UNVERIFIED LIVE. Paste the cookie of a restricted test account. Note whether a reason and end date appear and match the
website. Add it anyway. Pass: it is listed as restricted and is not launched.

### 105. Joining an account's server

UNVERIFIED LIVE. With presence on and one account in a public server, launch a second from **Join … server**. Pass: both
are in the same server.

### 106. Client actions and double-click

1. Show, minimise and close a client from its account's menu. Pass: only that client is affected, and it closes at
   once.
2. Turn on **Double-click launches**. Pass: a double click launches, and F2 still edits the alias.

### 107. Keep the PC awake

Set Windows to sleep after one minute, turn the setting on and leave a client open for three. Pass: the PC stays awake, and
`powercfg /requests` (as administrator) names Suigin. Close the client. Pass: the request is gone and the PC sleeps.

### 108. New notifications

Turn on **A launch fails** and launch an account without a sign-in. Pass: one notification, without a link or cookie.

### 109. Account menu past the edge of the window

1. Make the window small and right-click an account. Pass: the whole menu shows, past the edge of the app, without a flash.
2. Open **Add to group**, then pick an entry. Pass: the submenu shows in full and the menu closes.
3. Do it near the bottom and right edges of the screen, on a second monitor and at 150% scaling. Pass: it stays on that
   monitor.
4. Press Escape, click in the app, click another program, press the three-dot button twice. Pass: each closes the menu.
5. With Narrator on. Pass: the menu opens inside the app and is read out.

### 111. A group's processors and frame rate

1. Put three accounts in a group, set **Split the processors** on. Launch the group. In Task Manager, Details, set the
   Processor column and compare the Affinity of the three Roblox clients. Pass: together they use the logical processors
   without overlapping, as evenly as the count allows (8 threads and 3 clients: 3, 3, 2).
2. Close one. Pass: the other two take the freed share within a scan or two.
3. Give one account its own limit in Edit. Pass: it keeps that, and the others share the rest.
4. Set **Frame rate cap** to 20 and launch. Pass: the clients report about 20 FPS in the Shift+F5 stats, unless the
   account has its own cap or the default in Settings, Launching is set. An account with no cap and no group takes the
   default.
5. Set the cap to 300. Pass: refused with no change.

### 110. Scripts for each account

UNVERIFIED LIVE. Needs a script host you approved in Settings, Scripts, and test accounts only.

1. Helpers only: with no host folder approved there is no **Scripts** entry in the sidebar.
2. Open **Scripts** (Ctrl+6). Press **New script**, rename it, type `print(game.Players.LocalPlayer.Name)` and press
   **Save**. Pass: it shows in the list and stays after a restart. Try a name another script has: refused beside the
   name.
3. Give the script two accounts. With the setting off in Settings, Scripts, pass: no `suigin-account-*.lua` file is in
   the host's autoexec folder.
4. Turn on **Run scripts in your accounts' clients** and accept the notice. Pass: one file per given account appears,
   each named `suigin-account-<account id>-<script id>.lua`, and your own scripts there are untouched.
5. Launch both accounts. Pass: the print shows only in the given account's client, and the other client loads the file
   and does nothing (check its executor console if it has one).
6. Untick one account and save. Pass: its file goes; the other stays. Turn the setting off. Pass: both go.
7. Delete the script. Pass: its files go. Remove the host. Pass: no `suigin-account-*.lua` remains.
8. If nothing runs: try a `.luau`-only executor question first, then whether `game:GetService` works at autoexec time.

### 60. WebShare residential session checks

In Settings, Proxies, choose **WebShare residential**, enter your API key and accept the notice. Run **Check** on
one spare account. Pass: it reports healthy, the WebShare dashboard shows a request from the `p.webshare.io`
gateway, and no password or key appears in the log. Try a wrong key: one notice names the key, not its value.

### 61. WebShare country and second account

Set Exit country to a country your plan has (for example `gb`) and check two accounts. Pass: each account uses a
different exit address, and changing the country makes a new exit. With an unavailable country, the check fails
(or goes directly when that is allowed) and nothing is sent to Roblox through the gateway.

## Not ready to run

### 17. Updates

Needs two signed releases ([releasing.md](releasing.md)). Until then
Settings, About says "Updates are off in this build." It has to prove that an
installed copy and a portable copy each update from one release to the next.
