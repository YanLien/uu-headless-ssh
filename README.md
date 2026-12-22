# uu-headless

Use `uu` on macOS or Linux to open remote terminals, run commands, and transfer files over UU Remote. Each connection goes directly to a device on your UU account. One connection can host several independent shells.

## Install

You need Rust and Cargo, Python 3.9 or later, Git, and a C compiler. On macOS, install the Xcode Command Line Tools for Swift. Linux builds work without GTK, X11, or a display server.

```sh
git clone https://github.com/YanLien/uu-headless-ssh.git
cd uu-headless-ssh
python3 scripts/build.py --install
```

The installer builds a release version and links `~/.local/bin/uu` to the launcher. Add that directory to `PATH` or run `./bin/uu` from the repository. If another program owns the short command, the installer stops before replacing it.

**macOS** uses the existing login from the official UU Remote app. Keep the main app running so the controller can check for an active remote connection. If only the daemon is running, start the app in the background with `open -g -j -a /Applications/UURemote.app`. On macOS, `uu login` checks the existing login.

**Linux** supports interactive sign-in. Run `uu login` in a private terminal, scan the QR code in the UU Remote mobile app, and confirm on your phone. The default login file is `$XDG_CONFIG_HOME/uuremote/config.json` or `~/.config/uuremote/config.json`. An existing compatible login works too.

To select an existing private login file, set `UU_HEADLESS_AUTH_CONFIG` to its absolute path. Use a regular file owned by your user, with mode `600` and no symlink. Required string fields are `user_id`, `device_id`, `client_id`, `token`, and `csrf`. The `system_id` field is optional. Keep login data separate from [target aliases](#target-aliases).

## Connect and open a shell

```sh
uu devices                   # List devices on your account
uu connect                   # Pick a device and keep the connection open
uu shell                     # Create or resume default/main
```

In the picker, press ↑ or ↓ or type a row number, then press Enter. The star marks the default. Press `/` to search names, aliases, or IDs. Ctrl+U clears the search. Outside search mode, R refreshes the list and Q cancels. If discovery fails, the picker can still show configured targets.

To skip the picker, run `uu connect DEVICE_ID` or use an alias such as `uu connect office`. Replace `DEVICE_ID` with the ID shown by `uu devices`. For a one-off shell you can run `uu shell office` directly.

**Press Ctrl+] to detach.** Run `uu shell` again to resume the same shell. Type `exit` to end it. If another window already has `default/main` attached, detach there first or open a separate terminal.

On macOS, drag to select text, press Cmd+C to copy, and press Cmd+V to paste. Ctrl+C interrupts the remote program. To give a remote application control of the mouse, run `UU_TERMINAL_MOUSE=remote uu shell`. On Linux, set `UU_TERMINAL_MOUSE=local` to keep drag selection local.

The target must be online and provide the UU terminal service. Windows typically starts PowerShell. A Linux target needs its own UU device ID and a compatible host service, such as the upstream Linux host. Installing the controller or signing in alone does not enable incoming connections. A Windows controller is still pending.

## Disconnect and clean up

| Goal | Command |
| --- | --- |
| Leave a shell running and return to your local prompt | Ctrl+] |
| Inspect the current connection | `uu status` |
| List groups and terminals | `uu sessions` and `uu terminal list default` |
| Stop the idle connection and keep remote terminals | `uu disconnect` |
| End one terminal | `uu terminal close default main` |
| End every terminal in a group and remove the group | `uu session close default` |
| Inspect local recovery records | `uu cleanup --list` |
| Verify and clean up abandoned temporary terminals | `uu cleanup` |

Detach active clients before disconnecting. A connection opened by `uu connect` stays open until you disconnect or the transport fails. Implicit connections expire about 10 seconds after the last client leaves. After disconnecting, specify the target when needed, for example `uu cleanup office --list`.

## Target aliases

Copy `config.example.json` to `config.json` in the installation directory and substitute actual UU IDs. Run `uu targets` to check your aliases.

```json
{
  "version": 2,
  "default": "office",
  "targets": {
    "office": { "device_id": "OFFICE_DEVICE_ID" },
    "lab": { "device_id": "LAB_DEVICE_ID" }
  }
}
```

An explicit alias or ID takes precedence. Commands with an optional target prefer the current explicitly held connection, then the configured default or sole target. Temporary jobs never change the current device. Noninteractive `connect` and `connect --json` skip the picker and use the specified or configured target. Disconnect before switching devices.

Use `--config PATH` or `UU_HEADLESS_CONFIG` to select a different alias file. The short command resolves the installation directory even when launched through a symlink from another working directory.

Each target accepts only `device_id`. Legacy flat configurations retain the alias `windows` for `uu_device_id`. Historical SSH fields create no additional targets. The launcher rejects `via` and `ssh` target definitions. The compatibility script `connect.py` forwards to `connect` or `check`.

## Sessions and terminals

A session is a named group. Each terminal in the group runs its own shell. The following example creates two shells on the same device.

```sh
uu connect office
uu session new dev
uu terminal new dev --name api
uu terminal new dev --name logs
uu sessions
uu terminal list dev
uu terminal attach dev api
```

In another window, run `uu terminal attach dev logs`. A terminal name is unique within its group. Numeric selectors refer to stable terminal IDs. With an explicit target, use `uu terminal new office dev api`. For multiple closures, specify the target, for example `uu terminal close office dev api logs`.

Named creation prints the terminal ID and an attach command. Omitting the name assigns `terminal-ID`, prints the numeric ID to stdout, and sends hints to stderr. For automation, `--json` returns `session`, `name`, `terminal_id`, and `persistent`. Older records gain names on the next successful metadata update.

The controller stores groups locally for each account, controller, and target. Retained terminals survive a disconnect or broker restart. Other controllers have their own groups. The official app can still show the underlying terminals.

On transport loss, `uu shell` and verified interactive attachments retry after 1, 2, and 4 seconds. Each attempt checks the device, group UUID, terminal ID, and creation time. The client stops if the terminal has ended or its identity changes. It never replays commands or keystrokes.

The legacy `new`, `attach`, `close`, `list`, and `terminal` commands address ungrouped terminals. Use `uu list --device DEVICE_ID` for the native inventory. The legacy JSON field `session_id` identifies a terminal. See [Terminal multiplexing](docs/terminal-multiplexing.md).

## Run commands without a local TTY

```sh
uu exec office --command 'Get-Date' --json
uu exec office --timeout 30 -- cmd /d /c ver
printf 'uname -s; exit 7\n' | uu exec lab --stdin --json
```

Use `-- PROGRAM ARGS...` to pass literal arguments, `--command SCRIPT` to use the target shell, or pipe a UTF-8 script to `--stdin`. Piped input is the default. Set `--cwd PATH` for a working directory. Shell detection is automatic. Override it with `--shell sh|powershell|pwsh|cmd`.

For native programs on Windows, use `--` to preserve spaces and embedded quotes. For example, if the Windows target already has an SSH client configured, give it the complete server command as one argument.

```sh
uu exec office --json -- ssh.exe -T -o BatchMode=yes my-server 'printf "%s\n" "two  spaces"'
```

| Option | Default | Range |
| --- | --- | --- |
| `--timeout` | 60 seconds | 1–86400 seconds |
| `--output-limit` | 1 MiB | 1 KiB–16 MiB, combined across streams |
| Script input | UTF-8 | 64 KiB via stdin or 16 KiB in command arguments |

Windows returns `output_kind: "separate_pipes"`. Plain mode writes the raw streams to local stdout and stderr. JSON includes `stdout` and `stderr` as UTF-8 text plus `stdout_base64` and `stderr_base64` for exact bytes. The compatibility fields `output` and `terminal_output_base64` combine chunks in arrival order. The text view normalizes CRLF to LF.

POSIX shells return `output_kind: "merged_terminal"`. The `output` field strips terminal escapes, and `terminal_output_base64` preserves the original merged bytes.

JSON also includes `exit_code`, `timed_out`, `cancelled`, `output_truncated`, `cleanup_confirmed`, and `session_id`. Normal commands preserve exit codes 0–255. A timeout returns 124. SIGINT or SIGTERM returns 130. Exceeding the output limit cancels the job. Each job has a temporary terminal and waits for cleanup. Unconfirmed cleanup returns 1. An early failure before execution leaves `exit_code` null.

## Transfer files

```sh
uu ls office 'C:\Windows\Temp' --json
uu put office ./archive.tar 'C:\Users\Public\Downloads\archive.tar'
uu get office 'C:\Users\Public\Downloads\archive.tar' ./download.tar
uu rm office 'C:\Users\Public\Downloads\archive.tar'
uu put lab ./archive.tar /home/user/archive.tar
```

File operations require an explicit target, the UU file service, and sufficient remote permissions. Quote paths containing spaces. Use `--` to pass paths beginning with a dash. Transfers and removal operate on single files. They reuse the existing connection without opening a terminal.

Each device supports one transfer at a time. A second request returns a busy error. Downloads publish a private staging file exclusively in the destination directory. Uploads reject an existing name, but simultaneous remote writes can race because the protocol lacks atomic exclusive creation.

Use `--json` and `--timeout SECONDS` where needed. The default timeout is 300 seconds. SIGINT, SIGTERM, and SIGHUP cancel the transfer and return 130. A timeout returns 124. If the client cannot confirm cancellation, it marks the file channel unusable. Close local clients and disconnect before retrying.

## Inspect connections

```sh
uu status office --json
uu connections --json
uu check office
```

`status` and `connections` inspect local state without signing in, joining a room, extending the idle deadline, or creating files. `check` contacts the remote terminal service and returns JSON with `kind: "terminal-service"` without opening a shell. `uu devices` uses read-only account discovery.

Snapshots show `state`, `uptime_seconds`, `local_clients`, `sessions`, `terminal_sessions`, `explicit_connection`, file status, `cleanup_records`, and `orphan_records`. The `wire_session_id` field is an internal routing tag. Client counts exclude the status query itself.

| State | Meaning |
| --- | --- |
| `connected` | The broker returned a snapshot. |
| `stopped` | No usable broker was found. A leftover socket is marked `stale_socket`. |
| `starting_or_closing` | The lock is held while the socket is unavailable. |
| `running_status_unavailable` | The broker holds its lock but cannot return a compatible snapshot. |
| `inspection_failed` | One endpoint could not be inspected. Other entries remain visible. |

Specify the target if inspection cannot identify the current device. The controller reuses a live broker for the same device. An identity lock prevents competing connections to different devices. On macOS, an active official remote session or an unavailable app status check blocks a new connection. Linux checks for other native UU host or viewer processes owned by the same user.

**Error 2007** means UU rejected an outdated client. Update the checkout, run `python3 scripts/build.py --install`, then verify with `uu check`. If an older broker lacks a feature, detach active clients, disconnect, and connect again.

## Recover interrupted jobs

```sh
uu cleanup office --list
uu cleanup office
uu cleanup office --forget RECORD_ID
```

The broker records ownership before opening a temporary terminal. It checks old records before creating another terminal or when you run `cleanup`. Device checks and group listings do not trigger automatic deletion. Confirmed attachment releases the previous automatic cleanup responsibility.

Recovery verifies the device, account, controller, terminal ID, and creation time. Most hosts require a detached terminal. On native Windows, a temporary shell can remain marked running after a crash. Eligible records require a second inventory 250 ms later with unchanged activity. A missing or reused ID retires the stale record. Uncertain ownership, recent activity, or a timeout leaves the record pending. Each recovery pass has an approximately eight-second deadline.

Review `pending` if cleanup returns a nonzero status. Offline listings show `remote_checked: false` and may include active records. Use `--forget` only after reviewing the remote terminal and stopping the broker. It removes one local record and leaves the remote process running.

State lives in `~/Library/Application Support/uu-headless` on macOS and `$XDG_STATE_HOME/uu-headless` or `~/.local/state/uu-headless` on Linux. Set `UU_HEADLESS_STATE_DIR` to an absolute path to override it. The `cleanup` subdirectory stores private metadata without commands, output, or credentials.

## Build and test

The [pinned upstream](https://github.com/VallierDev/uu-remote-linux) revision is in `UPSTREAM.txt`. The builder applies `macos-headless.patch`, preserves compatible local edits, and stops on unknown conflicts. A pin upgrade saves the previous checkout under `.build/previous-*/upstream`. Use `--debug` for a development build.

To cross-compile on macOS with Zig, install the Rust target and use the supplied compiler wrappers.

```sh
rustup target add x86_64-unknown-linux-gnu
CC_x86_64_unknown_linux_gnu="$PWD/scripts/zig-cc.py" \
AR_x86_64_unknown_linux_gnu="$PWD/scripts/zig-ar.sh" \
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$PWD/scripts/zig-cc.py" \
python3 scripts/build.py --target x86_64-unknown-linux-gnu
```

Cross-builds go to `.build/dist/TARGET/bin`. The wrappers default to x86_64 Linux with glibc 2.28. Override the Zig target with `UU_ZIG_TARGET`. Run `--install` only for native builds.

```sh
cargo test --locked --target-dir .build/native
cargo clippy --locked --target-dir .build/native --all-targets -- -D warnings
python3 -m unittest discover -s tests -v
```

For backend tests, use a short temporary directory to fit Unix socket path limits.

```sh
cd .build/upstream
TMPDIR=/tmp cargo test --locked --features headless-tools --bin uuremote-viewer -- --test-threads=1
```

See the [design](DESIGN.md), [validation history](WORKPLAN.md), and [controller checks](https://github.com/YanLien/uu-headless-ssh/actions/workflows/controllers.yml). Keep local configuration, build caches, and binaries out of version control.

This third-party compatibility project is independent of NetEase. UU updates may require new protocol support. Licensed under [GPL-3.0](LICENSE).
