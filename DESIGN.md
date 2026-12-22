# UU controller design

The controller connects to a target through UU. The target supplies the shell and file services. The command model is the same for every target platform. The current controller runs on macOS and Linux. A Windows controller would need sign-in, console, IPC, and build support.

## Terminology

| Object | Identity | Lifetime |
| --- | --- | --- |
| Target | UU device ID, optionally addressed by a local alias | The device on the account |
| Connection | One local broker per device | Explicitly held or released after an idle timeout |
| Session | Name and persistent UUID | A local group of zero or more terminals |
| Terminal | Stable remote ID and original creation time | A remote shell and its child processes |
| Transport route | Wire ID | One stream within the peer |

```mermaid
flowchart LR
    C[UU connection] --> A[dev]
    C --> B[build]
    A --> A1[api]
    A --> A2[logs]
    B --> B1[api]
    B --> B2[logs]
```

UU's native TERM `session_id` identifies a terminal. A named group belongs to one controller, account, and target. The official app can see the remote terminals. Group metadata stays on the controller that created it. Existing ungrouped terminals remain outside managed groups.

## Public interface

```text
uu login
uu devices [--json]
uu targets [--json]
uu connect [TARGET] [--json]
uu shell [TARGET]
uu disconnect [TARGET]
uu connections [--json]
uu session new [TARGET] NAME [--json]
uu session list [TARGET] [--json]
uu sessions [TARGET] [--json]
uu session close [TARGET] NAME [--json]
uu terminal new SESSION [--name NAME] [--json]
uu terminal new TARGET SESSION [NAME] [--json]
uu terminal list [TARGET] SESSION [--json]
uu terminal attach [TARGET] SESSION NAME_OR_ID
uu terminal close SESSION NAME_OR_ID [--json]
uu terminal close TARGET SESSION NAME_OR_ID... [--json]
uu exec [TARGET] [OPTIONS] -- PROGRAM [ARGS...]
uu exec [TARGET] [OPTIONS] --command SCRIPT
uu exec [TARGET] [OPTIONS] --stdin
uu ls TARGET REMOTE [--json]
uu put TARGET LOCAL REMOTE [--json]
uu get TARGET REMOTE LOCAL [--json]
uu rm TARGET REMOTE [--json]
uu cleanup [TARGET] [--json]
uu cleanup [TARGET] --list [--json]
uu cleanup TARGET --forget RECORD_ID
uu status [TARGET] [--json]
uu check [TARGET]
```

Running `uu` alone prints help. Interactive `connect` merges aliases and account devices by ID, excludes the controller, and accepts navigation, search, numeric selection, and refresh. Explicit targets take precedence. JSON and noninteractive connect requests use a configured default or sole target when the user omits the device.

For other commands with optional targets, the launcher inspects local brokers and prefers the sole explicitly held connection. An implicit connection cannot redirect subsequent commands. With no active selection, the launcher uses the configured default or sole target. Ambiguous state requires an explicit choice.

The legacy flat commands `new`, `attach`, `close`, `list`, and `terminal` operate on ungrouped terminals. The launcher negotiates `connection_session`, `session_groups`, `terminal_names`, `ensure_shell`, and `verified_attach` before using newer operations. A running broker retains its executable until shutdown. Older brokers can still support numeric attachment and unnamed creation.

## Direct targets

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

Substitute real device IDs from `uu devices`. A target contains its own `device_id`. The parser rejects `via` and `ssh`. Legacy flat files retain `uu_device_id` under the historical alias `windows`. Loading a file leaves it intact and ignores old SSH fields. The compatibility script `connect.py` invokes `connect` or `check`.

Signing in sets up the local controller identity. Receiving connections requires a compatible host service on the target. The public API currently covers terminals and files. Future port forwarding would require separate validation of peer sharing, identity conflicts, and host support.

## Runtime and platform boundaries

```mermaid
flowchart LR
    A[Controller] --> P[Local platform adapter]
    P --> U[Connection broker]
    U <-->|UU protocol| B[Remote host]
    B --> T[Shell and file services]
```

`uu` is the short entry for `uu-headless`. The Rust launcher resolves the device and runs the foreground client with the caller's TTY. Managed shells supervise the client for reconnects. The same backend executable provides both client and broker modes. Each attached foreground uses the caller's terminal directly.

| Component | Responsibility |
| --- | --- |
| `src/cli.rs`, `src/config.rs` | Commands, alias validation, and target resolution |
| `src/catalog.rs` | Read-only discovery and interactive device selection |
| `src/broker.rs` | IPC, startup locks, status, and shutdown |
| `src/shell.rs` | Persistent identity and reconnect policy |
| `src/platform.rs`, `scripts/credentials.swift` | Authentication sources, platform checks, and state paths |
| `scripts/build.py`, `UPSTREAM.txt`, `macos-headless.patch` | Pinned upstream checkout, protocol changes, builds, and installation |

macOS uses a compiled Swift helper to pass an existing app login to the child in memory. Linux reads a compatible private login file. The launcher clears inherited account overrides. An explicit `UU_HEADLESS_AUTH_CONFIG` must pass ownership, permissions, and structure checks before network startup. Terminal IPC carries no credentials.

Linux sign-in holds the identity lock during device initialization and QR confirmation. Saving uses a private temporary file, synchronization, and atomic replacement while retaining the device identity. Terminal mode uses nominal display metadata and keeps desktop capture disabled. The headless build uses English diagnostics regardless of the host locale. User data and remote output retain their original language.

Runtime paths are `/private/tmp/uu-headless-UID` on macOS and `/tmp/uu-headless-UID` on Linux. The launcher validates ownership and private permissions for directories, locks, and sockets. The Linux `headless-tools` build skips the display engine, GTK, screen capture, and desktop input injection.

## Connection sharing and shutdown

One signaling WebSocket and WebRTC peer serve all local clients for a device. Aliases pointing to the same device share that broker. A per-device lock serializes startup. An inherited identity lock prevents competing connections to different devices. Older brokers are detected through live private sockets.

The launcher first tries an existing broker. Before starting a new one, macOS checks official app activity and stops if the result is unknown or busy. Linux checks process owners and names in `/proc` for other native UU hosts or viewers. This process check is conservative and cannot establish remote-control activity.

- Explicit connections remain open until disconnect or transport loss. Implicit connections expire after about ten idle seconds.
- Closing a temporary client triggers cleanup and waits for acknowledgement. Leaving a retained shell detaches the stream. An explicit close or remote `exit` ends the terminal.
- Active clients, pending handshakes, and cleanup tasks prevent manual disconnect. Shutdown retries outstanding cleanup, reports unresolved IDs, and waits for the device lock to be released.
- Failed launches release their lock after the child has been reaped. A successful launcher leaves the inherited lock with the broker.

## Persistent groups and reattachment

The private metadata document stores group names, UUIDs, terminal names, stable IDs, and creation times. A profile holds up to 128 groups and 1,024 terminals. Reads reject symlinks, special files, invalid identities, oversized documents, and malformed metadata. Updates use private staging, synchronization, and atomic replacement.

Names are unique per group. Purely numeric selectors address IDs, and terminal names cannot start with a hyphen. Version 1 entries receive unique `terminal-ID` names in memory. The next successful update writes version 2. Missing or duplicate names in version 2 cause an error.

The broker serializes name resolution, creation, ownership checks, and handoff under the open lock. A recreated group has a new UUID. An earlier open cannot register a terminal in its replacement. The broker saves membership before detaching and releasing temporary ownership. An interrupted creation can leave an exited entry that an explicit close can retire.

`EnsureShell` checks `default/main` under the same lock. If that terminal disappeared or its ID was reused, the broker retires only its stale membership. Duplicate IDs or uncertain timestamps stop the operation. Verified attachment compares group UUID, stable ID, and creation timestamp against the current membership and host inventory.

After transport loss, the foreground backend signals the supervisor with exit code 75. The supervisor retries after 1, 2, and 4 seconds. Broker startup, capability checks, pin restoration, and interrupted verified handshakes share the retry budget. A stable attachment of at least 30 seconds resets it. The supervisor reuses the same identity and never replays user input. Explicit refusals, detach, and remote exit end the attempt.

The broker assigns increasing positive wire IDs from a randomized starting point. It excludes inventory IDs and active routes and never reuses a creation route within the peer. Hosts returning shared route zero support only one active attachment. See [Terminal multiplexing](docs/terminal-multiplexing.md).

## Noninteractive execution

`OpenExec` creates an owned temporary terminal. The broker reads the shell descriptor from the inventory row that established ownership. Only a recognized shell enum reaches the launcher. The client sends encoded input after a randomized READY marker. POSIX attempts to disable echo and uses BEGIN and END markers around merged terminal output.

Windows reads compressed input without echo. Native argv uses Windows CRT quoting. PowerShell scripts travel over child stdin. The wrapper drains stdout and stderr concurrently and sends records containing sequence, channel, content, and a SHA-256 digest. The reader accepts only consecutive verified records. The sender caches eight records, waits for acknowledgement, and clears the temporary console between batches. Lost acknowledgements trigger retransmission and deduplication. Closing the session acknowledges the final exit record. Exhausted retries or a missing final status fail the job.

The foreground reads IPC frames in a dedicated task so cancellation during a partial read cannot corrupt the cleanup acknowledgement. It waits for `Closed` after requesting closure. If the client dies, the broker retains ownership. Input and output limits are independent. Windows exposes `separate_pipes` and a merged compatibility view. POSIX exposes `merged_terminal`.

## File transfers

The broker routes CONTROL, BINARY, and FILE messages on the shared peer. A Windows host has served file requests on a `capture_type=8` connection. A single receive cursor requires an exclusive transfer slot. A second file job gets a busy error. Terminal jobs continue independently.

Client EOF, Close, or broker shutdown triggers cancellation. The worker finishes the remote transfer window before returning `FileDone`. Upload cancellation matches the remote completion reply. Download cancellation rejects outstanding blocks until the transfer ends. Unconfirmed cleanup disables channel reuse. Queue overflow ends the transfer with an error.

Downloads use a private `0700` directory and `0600` file. A same-filesystem hard link publishes the result exclusively. Failure removes only the job's staging files. Remote uploads check for an existing name, but the protocol lacks atomic exclusive creation. Remote file permissions still apply.

## Passive diagnostics

`Inspect`, `Features`, and Ping leave the idle deadline intact. Inspection excludes its own client and reads only local metadata. `sessions` contains named groups, `terminal_sessions` describes active terminals, and `wire_session_id` identifies an internal route. `explicit_connection` records the pin.

Inspection checks existing locks and sockets without creating or deleting paths. An invalid endpoint produces an individual `inspection_failed` entry. The launcher requires explicit selection when the current device cannot be established. The capability check precedes job creation.

## Ownership and recovery

Before OPEN, the broker synchronously records intent. After identification, it records the stable ID and positive `created_at_ms` from the first inventory. Records include the target, account and controller fingerprints, and a random broker identity. The journal excludes commands, terminal output, and credentials.

The next creation or explicit `cleanup` checks old records. Ordinary recovery requires a matching detached terminal, then verifies removal after KILL. A missing ID or changed timestamp retires the old record. Missing confirmation, incomplete identity, network errors, and timeout leave records pending. The protocol performs comparison and KILL in separate requests.

Native Windows can report `running` even after the previous broker dies. Eligible version 2 temporary records use `windows_ephemeral`. Recovery checks the owner and creation identity, waits 250 ms, and checks state and `last_active_ms` again. Any activity change blocks cleanup. Older records use `detached_only`. Other controllers' attachments cannot be ruled out by the activity check.

Explicit attachment clears old cleanup responsibility after the host acknowledges OPEN. New-terminal recovery skips the current broker's records. Session listings and service checks never trigger recovery. Closing a group persists progress after each member and leaves unresolved entries available for retry.

Per-device documents use private permissions, interprocess locks, atomic replacement, and file and directory synchronization. Malformed or unknown versions stay on disk for review. Offline inspection requires neither network access nor sign-in. Forgetting a record requires the startup lock and affects only the selected local record.
