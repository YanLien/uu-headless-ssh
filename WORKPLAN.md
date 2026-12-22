# Implementation status and validation history

The controller connects to each target through UU using that device’s own UU ID. Earlier SSH tests provide historical context only. Direct Linux target testing still requires an online Linux host running the UU remote service.

| Area | Status |
| --- | --- |
| Noninteractive execution | Input, timeouts, exit codes, cancellation, and cleanup are implemented. Windows checks covered execution, timeouts, and cancellation cleanup. |
| File transfer | Windows checks covered binary round trips, overwrite protection, upload cancellation acknowledgments, single-file deletion, and channel reuse. |
| Diagnostics | Windows checks covered connection snapshots, client status, and capability checks. Passive queries leave the idle deadline unchanged. |
| Concurrency | Named Windows terminals passed the checks below. Routing simultaneous Windows sessions with frame address zero remains open. Testing across devices and reconciling ownership across controllers also remain open. Competing connections are guarded. |
| Controllers | The native Linux controller supports first login and passed 30 CLI checks on hardware. Installing the controller alone does not enable incoming UU connections. Windows controller support is pending. |
| Resilience | A 30-minute run completed 445 queries without an unexpected disconnect. Pausing the test broker for 65 seconds interrupted signaling. Recovery and opening a fresh terminal succeeded. Whole-machine sleep, a real network outage, and login expiry remain untested. |

## Validation history

- **2026-11-14** — Windows and SSH checks used a connection path that has since been retired.
- **2026-12-05** — Checks covered device metadata, Windows command cleanup after broker termination, and explicit PTY reattachment. The direct connection suites passed 23 launcher, 32 CLI, and 251 backend tests.
- **2026-12-06** — The macOS controller passed 20 [terminal multiplexing checks](docs/terminal-multiplexing.md#validation) against Windows.
- **2026-12-22** — Across three interruptions of the test broker, the Windows shell retained its PID and state. SHA-256 checks matched for mixed UTF-8 payloads of 2,176, 17,408, and 69,632 bytes. The largest took about 14 seconds. These checks simulated interruptions locally. The regression suites passed 321 backend, 33 launcher, and 48 CLI tests.
- **English interface** — With `UU_LANG=zh`, 321 backend, 33 launcher, and 49 installed CLI tests passed. One launcher subprocess fixture was intentionally skipped.

## Test boundaries

Use the CLI and text protocols without controlling the screen. Clean up only verified resources created by the test. Preserve existing UU services and unrelated tasks. Automatic restart after an update is outside this test plan.
