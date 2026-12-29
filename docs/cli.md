# Command line

`suigin` does the common jobs without the window.

```
suigin list
suigin status
suigin launch <account> --place <id> [--job <server id>]
suigin launch <account> --place <id> --private-server <link>
suigin launch <account> --follow <username or user ID>
suigin done <account>
suigin undone <account>
suigin group list
suigin group launch <name>
```

`status` prints counts and the version, never names: accounts, ok, expired,
moderated, needing a security check. With Suigin open it adds the clients running
and the uptime.

`done` marks an account as finished and `undone` takes the mark away. An account
that is signed out, restricted, asked for a security check or failed to launch
keeps the state that says why. Through the app they need "List accounts" and
"Change account details", and also "Start games" while the group's timed switch
or removing finished accounts is on. The app tells the completion webhook. With Suigin closed no webhook is sent.

`<account>` is an alias, username or user ID, ignoring case. A name that fits two
accounts is an error that lists them. `<name>` of a group ignores case too.

`group launch` leaves out finished, signed-out, restricted and running accounts.
Through the app it succeeds even when that leaves none to start.

Options for every command: `--json`, and `--password-stdin`, which reads the
vault password from the first line of standard input. Without it, a protected
vault asks on the terminal without showing what you type. Passwords, tokens and
cookies are never taken as arguments. A private server link is an argument, so
your shell may keep it in its history.

## With Suigin open

Only one program can have the account file open. While Suigin has it, `suigin`
uses the app's [local API](local-api.md):

1. In Suigin, open Settings, Local API. Turn it on, allow "List accounts" (which
   `status` needs too, and
   "Start games" to launch), and make a token.
2. Set `SUIGIN_API_TOKEN` to the token. Set `SUIGIN_API_PORT` if the port is not
   7963.

Launches are then handed to the app and `suigin` returns at once. The token is
sent to whatever listens on that port of this PC, so keep the variables set only
while the app's API is on.

## With Suigin closed

`suigin` opens the account file itself and waits for each launch to start or
fail. The lock that lets several clients run belongs to the running program, so
`group launch` with several accounts stays open until those clients have
closed. Ctrl+C ends it sooner and leaves them running. Your watcher settings
apply while it is open, but timed switches between accounts run only in the app.

## AI assistants (MCP)

`suigin mcp` is a Model Context Protocol server on standard input and output. It opens no port and reads no files. The
assistant's program starts it, and it talks to the open app's local API.

1. In Suigin, open Settings, Local API. Turn on "Let other programs control this app" and make a token.
2. Allow only "List accounts". This is read-only. Add "Start games" only if the assistant should start and close games.
3. Add the server in your MCP client, with the full path to `suigin.exe`:

```json
{
  "mcpServers": {
    "suigin": {
      "command": "C:\\path\\to\\suigin.exe",
      "args": ["mcp"],
      "env": { "SUIGIN_API_TOKEN": "paste the token here" }
    }
  }
}
```

Set `SUIGIN_API_PORT` too if the port is not 7963. The client's settings file then holds the token, so keep it private.
Making a new token cuts the client off.

| Tool | Permission |
|---|---|
| `status`, `list_accounts`, `list_clients` | List accounts |
| `launch_account`, `close_client` | Start games |

What the tools return goes to the assistant and whoever runs it. That includes usernames, also when "Hide usernames" is
on: that setting is about the window only.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Done |
| 1 | Tried and failed |
| 2 | Wrong command line, or an ambiguous name |
| 3 | No such account or group, an empty group, or no account file |
| 4 | Refused: password, token, permission, or the app's API is off |

Problems go to standard error with what to do next.

## JSON output

One object on standard output. Fields are only added, never renamed.

| Command | Output |
|---|---|
| `list` | `{"accounts": [Account]}`, as in the local API |
| `status` | `Status`, as in the local API |
| `group list` | `{"groups": [{"name", "accounts": [account ID]}]}` |
| `done`, `undone` | `{"account", "done"}`, what was asked for |
| `launch` | `{"launches": [{"account", "status", "message"?, "next_step"?}]}` |
| `group launch` | the same, with `"group": <name>`; through the app also `"queued": <count>` |

`status` is `started`, `failed` or `cancelled` with Suigin closed, and `queued`
when handed to the app. The app does not say which accounts of a group it took,
so `launches` is empty unless it took them all. With `--json`, an error is the last line of standard
error: `{"error": {"code", "message", "next_step"}}`. Errors in the command line
itself are plain text.
