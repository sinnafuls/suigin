# Remote commands and the Windows service

Two optional parts. Both are off until you set them up, and neither installs or connects anything by itself. The app
works without them.

> [!WARNING]
> Whoever controls your command server, or has its token, can do everything you allow on **Settings > Remote**. With
> "Read cookies" allowed that is full access to your accounts. With "Write scripts" allowed it is code running in your
> clients, signed in as your accounts.

## The command channel

Set it up on **Settings > Remote**: the server's address, a transport, a token (16 to 512 printable characters, kept
encrypted with your accounts and only ever sent to the address that was in the field when you saved it), then "Accept remote commands" behind its notice. The notice is accepted for that one
address; changing the address turns the channel off, and accepting it for another address starts with no permissions.
Writing scripts, reading cookies and power each have a notice of their own. Imported settings and restored backups arrive with it off.
It runs only while the app is open.

The address must be `https://` or `wss://`. Plain `http://` and `ws://` work only for `localhost`, `127.0.0.1` and
`[::1]`. No names, passwords, `?` or `#`. Redirects are not followed. Certificates are checked against the roots Windows
trusts.

### Transports

These are Suigin's own protocol, shaped after the original's feature list. They have been tested against local mock
servers only, not against any existing server.

| Transport | What happens |
|---|---|
| HTTP long-poll | `POST <base>/clients/heartbeat` `{"version"}` on connecting and every 18 s; `GET <base>/commands/pull?wait=25` answers one command, `204` or an empty body; `POST <base>/commands/<id>/result` takes the answer. The token is in the `x-suigin-dev` header. |
| WebSocket | `<base>/ws/realtime`. The first message is `{"type":"authenticate","token"}`. Nothing is taken until the server says `{"type":"authenticated"}` (`unauthorized`, or closing with 1008, refuses). Commands are `{"type":"command", ...}`, answers `{"type":"result", ...}`. A ping every 18 s. |
| Socket.IO | Engine.IO 4 over a WebSocket only (no polling), default namespace, `<base>/socket.io/`. The token is in the connect packet's `token`. Commands are the events `server_actions` or `web_actions` with one object; answers are the event `client_action_ack`. |

A refused token stops the channel. Other failures are retried after 1, 2, 4 … 60 s, and after 10 failures in a row it
stops until you press **Reconnect** or change a setting. A message may be 256 KiB. Commands run one at a time, and no
heartbeat or ping is sent while one runs.

### Commands and answers

```json
{ "command_id": "8f1c", "action": "get_status", "payload": {}, "user_ids": [1] }
{ "command_id": "8f1c", "status": "ok", "detail": {} }
```

`command_id` is 1 to 128 printable ASCII characters without spaces. `status` is `ok`, `failed` or `ignored` (a repeat,
or an unknown action). The last 512 ids are written to `logs\remote-seen.json` before their command runs, so a repeat
is ignored even after a restart. If that file cannot be read or written, no command runs.

| Action | Needs | Payload, and what it does |
|---|---|---|
| `get_accounts` | the channel | Names, user ids, groups, saved places and state. No cookies, descriptions or custom fields. |
| `get_settings` | the channel | Only `launch_delay_seconds`, `shuffle_server`, `hide_usernames`, `toast`, `notify_on_disconnect`, `notify_on_session_expired`, `multi_instance` and `script_hosts` (how many). No paths, addresses or other settings. |
| `get_status`, `get_instances` | the channel | Counts; running clients. |
| `cancel_power` | the channel | `shutdown /a`, only while a `restart_pc` or `shutdown_pc` of this run of the app is still counting down; otherwise `ignored`. |
| `get_cookies` | Read cookies | `user_ids`, 1 to 25 per command, never "all". There is no rate limit, so repeated commands can read every account. Each account is logged before its cookie is given; the window shows a notice and **Settings > Remote** lists the latest reads. |
| `post_cookies` | Manage | `{"cookies": [..]}`, 1 to 25. Adds accounts or renews their cookie. |
| `delete_cookie` | Manage | `user_ids`. Makes a backup, then removes those accounts. |
| `clear_restricted_cookies` | Manage | Makes a backup, then removes accounts Roblox has moderated. |
| `refresh_sessions` | Manage | Checks `user_ids`, or all accounts. |
| `quit_roblox` | Manage | Cancels queued launches and closes every client. |
| `switch_account` | Manage | `{"group": "name"}` switches that group now, or `{"launch": "name"}` launches the group. |
| `post_settings` | Settings | Only `launch_delay_seconds`, `shuffle_server`, `hide_usernames`, `toast`, `notify_on_disconnect`, `notify_on_session_expired`. Any other field refuses the whole command. A delay is held between 1 and 3600 s. |
| `post_scripts` | Scripts | `{"name", "content"}`; `content` is at most 64 KiB. Writes `suigin-remote-<name>.lua` into the auto-execute folders of the script hosts you approved. `name` is letters, digits, `-`, `_`. A folder that fails does not stop the others; the command then answers `failed` and says in how many it was done. |
| `delete_script` | Scripts | `{"name"}`. Removes that file; no other file can be named. |
| `restart_pc`, `shutdown_pc` | Power | `shutdown.exe /r` or `/s` with `/t 60 /f`. The window shows a notice with a cancel button. |

A command runs at most once: if its result cannot be delivered, it is not run again.

Turning a permission or the channel off counts from the next command. Turning off "Write scripts" or the channel, or
changing the server's address, also removes every `suigin-remote-` script from the approved folders, as does removing a
script host's approval. One that cannot be removed is said, and tried again while the app runs.

### Logs

In the app's data folder under `logs`, one JSON line per entry, each file kept to 5 MiB plus one `.old`:
`remote-audit.log` (time, id, action, outcome) and `remote-cookie-audit.log` (time, id, account). Neither holds a
cookie, a token or a payload.

## The Windows service

`suigin-service.exe`, beside the app. It runs as LocalSystem and does two things: start and stop `suigin-app.exe` on the
console session, for the Windows user who installed it. It does not connect to the network and takes no commands from
the remote channel.

In an administrator's terminal, or from **Settings > Remote**:

```text
suigin-service install | uninstall | start | stop | status
suigin-service start-app | stop-app
suigin-service uac-never-notify | uac-restore
```

`install`, `uninstall` and `uac-never-notify` say what they will do and wait for `yes`. (`run` is what Windows uses.)

- The program is copied to `%ProgramFiles%\Suigin Service`, with its settings and a random 32-byte token that only
  SYSTEM and administrators can read. The log is `%ProgramData%\suigin\service.log`: fixed sentences only, at most
  1 MiB plus one `.old`.
- The service starts with Windows and restarts after a failure (5 s, 30 s, 120 s). A missing app only makes `start-app`
  fail; while something else holds the pipe's name, the service waits and tries again every 30 s.
- It starts only the `suigin-app.exe` that was beside it at install, by its full path, after checking that no link leads
  elsewhere. It starts it with the signed-in user's own rights, never its own, and only if that user is the installer.
  Starts are at least 3 s apart. No command carries a path.
- `start-app` and `stop-app` go over the pipe `\\.\pipe\SuiginService`, which only SYSTEM and administrators can open,
  with the token and a command id. The command checks that the pipe belongs to the service before it sends the token.
  `stop-app` asks the app to close (`suigin-app --quit`); it does not kill it.
- The app is installed per user, in a folder that user can write to. So the `suigin-service.exe` you elevate to
  **install** can be replaced by malware running as you; so can any program you elevate from such a folder. After
  installing, the copy under Program Files is used.
- Uninstalling Suigin does not remove the service: run `suigin-service uninstall` first. Updating Suigin does not update
  the installed copy: uninstall and install again. Files in use go when Windows restarts, and installing again needs
  that restart.

### UAC "never notify"

`uac-never-notify` sets, under `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System`,
`ConsentPromptBehaviorAdmin=0`, `EnableLUA=1` and `PromptOnSecureDesktop=0`, only where they differ.

> [!CAUTION]
> Any program an administrator runs can then take full control of the PC without asking, malware included. Suigin does
> not need this. Use it only on a machine you can afford to lose.

The values before are saved first. `uac-restore`, and `uninstall`, put back each one that still holds what Suigin set;
a value changed since is left alone. Running `uac-never-notify` again after such a change records the new value as
the one to put back.

## Not built

- The service does not restart the app by itself when it closes or crashes.
- No remote command reaches the service, so a server cannot start an app that is not running.
- No Socket.IO polling transport, namespaces or binary packets.
