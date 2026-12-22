# Terminal multiplexing

Each UU connection can host several **sessions**. A session groups independent terminals. Every terminal runs a shell such as PowerShell, Bash, or Zsh with its own processes, variables, working directory, and input stream.

## Open two terminals

Replace `office` with your target alias or device ID.

```sh
uu connect office
uu session new office dev
uu session new office build
uu terminal new office dev api
uu terminal new office dev logs
uu terminal new office build api
uu terminal new office build logs
uu sessions office
uu terminal list office dev
uu terminal attach office dev api
```

Open another local window and run `uu terminal attach office dev logs`. Both windows share one connection. The names `dev/api` and `build/api` refer to different shells. Pass group and terminal names as separate arguments.

For a single persistent shell, run `uu shell office`. It creates or resumes `default/main`. Press Ctrl+] to detach, then run the same command to resume. A second attachment to the same live terminal gets an error.

## Manage the current device

| Command | Effect |
| --- | --- |
| `uu connect TARGET` | Establish and hold a connection. |
| `uu session new dev` | Create an empty group. |
| `uu sessions` or `uu session list` | Show groups and terminal counts. |
| `uu terminal new dev --name api` | Create a retained terminal and print an attach command. |
| `uu terminal list dev` | List members, including entries marked exited. |
| `uu terminal attach dev api` | Attach by name or stable ID. |
| `uu terminal close dev api` | End a single terminal and keep the group. |
| `uu session close dev` | Close all members and remove the group. |
| `uu disconnect` | Release an idle connection while retaining groups and terminals. |

Use `--json` for management commands. Interactive attachment uses a real TTY. In the shell, `exit` ends the terminal. Closing the local window or pressing Ctrl+] detaches it. Disconnect refuses active clients.

An explicitly named terminal prints output like this.

```text
Terminal: api   ID: TERMINAL_ID   Session: dev
Attach: uu terminal attach office dev api
```

An unnamed terminal receives a unique `terminal-ID` label. The launcher prints the numeric ID to stdout and sends hints to stderr. JSON includes `session`, `name`, `terminal_id`, and `persistent`. The broker assigns names to old records in memory and saves them on the next metadata update.

Names must be unique within a group. Pure numbers select IDs. A duplicate name is rejected before opening a shell. Closing multiple members requires a target, for example `uu terminal close office dev api logs`. The broker resolves every selector before closing any member.

## Copy, paste, and reconnect

On macOS, drag to select text and use Cmd+C and Cmd+V. Ctrl+C goes to the remote application. The client filters mouse reporting requests while preserving unrelated terminal modes, including bracketed paste. A Ctrl+] byte inside bracketed paste travels as data. To pass mouse events through, use `UU_TERMINAL_MOUSE=remote uu terminal attach office dev api`. Linux users can opt into local selection with `UU_TERMINAL_MOUSE=local`.

After a transport failure, verified attachments try to resume the original shell after 1, 2, and 4 seconds. The client checks the original group UUID, terminal ID, and creation time. It stops on an identity change or explicit refusal. A reconnect never resends previously submitted commands.

## Persistence and ownership

Each controller stores private membership metadata per account and target. The official app displays the underlying terminals. Other controllers maintain independent groups. The flat commands `new`, `attach`, `close`, `list`, and `terminal` still address ungrouped terminals.

Group records contain a name, UUID, terminal names, stable IDs, and creation times. Recreating a group gives it a new UUID, so an earlier creation request cannot register a shell in its replacement.

Creation records temporary ownership before OPEN. The broker compares inventories to identify the new stable ID, records membership, detaches the stream, and confirms the terminal still exists before releasing automatic cleanup responsibility. If creation fails, the recovery journal retains unresolved work.

Closure checks the original ID and creation time before KILL. When a terminal disappears or an ID is reused, only its stale association is removed. The broker records progress separately for each member and notifies attached clients of an explicit close. Other groups continue running.

## Transport IDs

All terminals on one target share a signaling WebSocket and a WebRTC peer. UU TERM uses three identifiers in different contexts.

- The wire ID routes OPEN responses, STDIN, STDOUT, RESIZE, and DETACH.
- The stable remote ID supports reattachment, closure, and ownership checks. The CLI calls it `terminal_id`.
- The JSON field `session_id = 0` requests creation of a new native terminal.

Two distinct positive header IDs with `session_id = 0` produced two independent PowerShell processes on Windows. The broker increments a random positive starting ID, excludes existing IDs and active routes, and avoids reusing creation routes within the peer. A host returning shared route zero supports only one active client. An already occupied route is rejected.

A wire ID alone proves no ownership. UU has no atomic compare-and-kill operation. A separate controller can race the last inventory check.

## Validation

On 2026-12-06, the macOS controller passed 20 checks against a native Windows host. The checks covered idle connection retention, four independent PowerShell processes in two groups, duplicate names, cross-group rejection, numeric and named reattachment, and selective closure. After a forced broker exit, the remaining terminals retained their PIDs, variables, and membership. Active clients prevented disconnect. Cleanup preserved pre-existing ungrouped terminals.

That revision also passed 271 backend tests, 26 launcher tests, and 45 installed CLI tests. One subprocess fixture was intentionally skipped. Linux x86_64 cross-compilation passed. See [validation history](../WORKPLAN.md) for later checks.
