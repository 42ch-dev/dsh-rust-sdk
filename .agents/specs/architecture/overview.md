# Specs: architecture overview

## Scope

The map of the crate: what exists today, how a host owns a runtime, and what the future **attach to a running DSH** path must add. It leaves the normative details to the sibling specs: the process layer in [`../runtime/dsh-runtime-process-lifecycle.md`](../runtime/dsh-runtime-process-lifecycle.md), the launch/home contract in [`../runtime/dsh-runtime-launch-contract.md`](../runtime/dsh-runtime-launch-contract.md), and the wire contract in [`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md).

## Current state

### What this crate is — and is not

`deepseek-harness-sdk` is a Rust client for the **SDK runtime**: a `dsh` CLI
process booted under a named profile that speaks newline-delimited JSON-RPC 2.0
over stdio. The crate can resolve the launch, own the child process, talk the
protocol, and expose typed high-level turns and low-level notifications.

It is not the DSH desktop/web application, and it does not speak that
application's HTTP/WebSocket API. It cannot list, resume, cancel, or inspect
sessions that a user created in a DSH window, and it cannot manage that
installation's settings or plugins.

Two product modes are therefore separate:

| Mode | Status | Owns the process? | Transport |
|---|---|---|---|
| **Owned runtime** (headless sdk profile) | Current | Yes | stdio JSON-RPC 2.0 |
| **Attached DSH** (the app the user already runs) | Future | No | The DSH application API (to be designed) |

The crate's bring-your-own rule is part of this separation: this repository
never downloads, bundles, installs, or discovers a runtime.

### Current architecture

```
application / supervisor
        │
        │  start / run / close_with
        ▼
┌────────────────────────────────────────────────────────────┐
│ DeepSeekHarness (Python-parity high level + observation)   │
│   Session::run, resume, wait, subscribe, working directory │
├────────────────────────────────────────────────────────────┤
│ HarnessClient (low-level)                                  │
│   request, initialize, prompt, resume, subscriptions       │
│   ProcessMonitor: pid / status / exit / stderr             │
├───────────────┬─────────────────────┬──────────────────────┤
│ read loop     │ stderr capture      │ notification fan-out │
│ stdout frames │ bounded tail + live │ broadcast + tree      │
└───────────────┴─────────────────────┴──────────────────────┘
        │
        ▼
  dsh --profile <name> [--patch <path>]...
  (child process + descendants)
```

### Launch and environment

`runtime::resolve_runtime` composes the exact launch (program plus `--profile`
and ordered `--patch` arguments). `Config::resolve_dsh_home` resolves
`Config::dsh_home` → non-empty `DSH_HOME` → `~/.dsh` and creates it at boot;
`compose_env` injects that absolute home, caller environment entries, and
optional model endpoint/credential variables. The parent environment is
inherited; the three keys with no upstream reader are stripped.

On Windows, a runtime must be a directly executable `.exe`. Npm's `.cmd`/`.ps1`
shims and Node.js scripts are rejected with `Error::Config` before spawn,
because the crate starts programs without a shell. The README's Route B
(platform wheel) and Route C (built executable) are the Windows paths.

### Process ownership

Every spawned runtime is contained:

- **Unix:** the child is its own process-group leader (`process_group(0)`).
  Graceful close signals the group with `SIGTERM` and then `SIGKILL`; forced
  close sends `SIGKILL` immediately. Dropping the containment guard kills the
  group.
- **Windows:** the child is assigned to a Job Object with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Closing or dropping the Job handle
  terminates every associated process. A job-assignment failure fails the
  spawn and kills the already-started child rather than leaving an uncontained
  runtime behind.

The containment guard lives with the client, not with the public observer. It
is released after the direct child is reaped and before background tasks are
joined, so a descendant holding a pipe cannot delay teardown.

### Lifecycle observation

`ProcessMonitor` is a cloneable observer that does not hold the client lock, obtained from either layer.
It exposes:

- `pid()`, `status()`, `is_running()`;
- `wait_for_exit()`, resolved from every terminal path (natural EOF, request
  fast-fail, close ladder, forced close, unconditional teardown);
- the retained stderr tail and a bounded live `StderrSubscription`;
- the same observer after the client closes or is dropped.

`ProcessStatus` is `Running` or `Exited(ProcessExit)`. `ProcessExit.success` is
true only for an unforced normal exit with code 0. Forced termination is not a
success even on Windows when the Job Object reports code 0.

`close_with(ClosePolicy::Graceful)` is the existing ladder.
`close_with(ClosePolicy::Forced)` skips cooperative shutdown and every grace
interval, terminates the runtime tree, and still reaps the direct child. Both
policies share the same unconditional teardown.

The startup `serverInfo` is retained by both layers: `server_info()` on
`HarnessClient` and `DeepSeekHarness`. It is diagnostic; the crate still
performs no version negotiation.

### Protocol layer

The crate models the SDK runtime protocol, not the wider DSH application API:

- requests sent: `initialize`, `session/prompt`, `session/resume`,
  `session/wait`, `session/working-directory/get`,
  `session/working-directory/set`, `shutdown`;
- notifications consumed: `session.event`, `session.status`, `subagent.started`,
  `subagent.finished` (unknown methods remain opaque);
- `Session::run` posts `session/prompt`, waits for the inbox receipt and root
  `idle`, and returns the Python-parity `RunResult`.
- `Session::id`, synchronous `Session::subscribe`, and synchronous
  `DeepSeekHarness::subscribe_session_tree` provide passive notification
  observation without a prompt; `Session::wait` wraps `session/wait` for an
  existing SDK-owned session (governed by
  [ADR: session observation and wait](../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md)).

`DeepSeekHarness` owns `HarnessClient` directly with no outer lock: ordinary
`&self` requests (including concurrent turns and a pending `Session::wait`)
interleave at the internal stdin write mutex while `&mut self` on
`close` / `close_with` statically guarantees exclusive access.
`session/wait` is intentionally unbounded by `request_timeout` (matching
`Session::run`'s unbounded waits; callers wrap in `tokio::time::timeout` for a
local bound). An individual turn has no cancellation RPC; `request_timeout`
only abandons the local wait. Closing the harness (especially with
`ClosePolicy::Forced`) ends the runtime and its in-flight work.

### Platform behavior

| Concern | Linux / macOS | Windows |
|---|---|---|
| Containment | process group | Job Object, kill-on-close |
| Close escalation | SIGTERM then SIGKILL | EOF grace then forced termination |
| Console window | n/a | `CREATE_NO_WINDOW` by default |
| Runtime target | executable or npm/Node-script shim with shebang | directly executable `.exe` |
| Runtime availability | configured binary or `DSH_RUNTIME_BIN` | same; npm's shim is rejected |

The crate contains no `unsafe` code. Windows Job ownership is provided by the
safe `win32job` wrapper behind a target-specific dependency.

### Future: attach to a DSH the user already runs

This is deliberately not implemented in the current runtime client. The SDK
stdio protocol lacks the operations the user-facing application needs, and the
already-running DSH is a different process with a different transport.

A future attach layer should be an additional adapter, not a change of
meaning for `DeepSeekHarness`:

1. **Discovery.** Find the running DSH application's endpoint and its supported
   API surface, separate from finding a runtime binary to spawn.
2. **Authentication.** Use the application's own loopback authentication and
   token lifecycle. Do not reuse a stdio runtime launch or write credentials to
   disk.
3. **Session control.** List existing sessions, attach to one, cancel an
   in-flight turn, answer pending approvals/user questions, and follow
   session events. These operations live in the DSH application API, not the
   SDK stdio protocol.
4. **Application state.** Resolve settings, models, plugins, and profiles
   through the application API where it exposes them.
5. **UI bridge.** Keep the attach adapter non-blocking for the host UI, with a
   bounded event stream and the same supervisor shape as the owned runtime.

The two modes should share an application-side control surface (for example a
`RuntimeControl` trait in the embedding app) rather than both pretending to be
`HarnessClient`. A host can then offer:

- **Start local runtime** — the owned mode in this crate; and
- **Control running DSH** — the future attach mode, when it is available.

The attach work requires an upstream DSH application API contract, loopback
security review, and a session-cancel/approval design. None of those is a
current public API of this crate, and none should be inferred from it.

### Deliberate limits

- No runtime installation, discovery, download, or bundling.
- No mid-turn cancellation RPC; forced close is process-level, not turn-level.
- No version negotiation; the runtime must match the documented protocol.
- No session list, settings, plugin management, or approvals.
- No protocol client-directed request handling; server requests are answered
  `-32601` by design.
- No attach to an already-running DSH; see above.
- No automatic restart supervisor; a host can use `ProcessMonitor` to observe
  exit and start a new harness.

### Using the crate from another Rust application

Depend on the crate (a git revision or release) and keep the client on a
dedicated runtime thread or Tokio runtime. The UI/audio path should receive
commands and events over channels and should never block on the protocol
client. A typical supervisor uses:

- `DeepSeekHarness::start` for an owned runtime;
- `DeepSeekHarness::process_monitor` for PID, exit, and stderr;
- `DeepSeekHarness::server_info` for the runtime identity;
- `Session::run` (or the low-level client) for a turn;
- `DeepSeekHarness::close_with(ClosePolicy::Forced)` for an immediate stop.

The external `vn-code` companion application is a worked consumer of this
shape.

## Invariants

- The crate speaks the SDK stdio JSON-RPC 2.0 protocol and owns its headless SDK-profile runtime; it does not speak the DSH desktop/web application API or attach to an already-running DSH.
- The crate never downloads, bundles, installs, discovers, or vendors a runtime; runtime acquisition stays bring-your-own.
- The crate contains no `unsafe` code; Windows Job ownership stays behind the safe `win32job` wrapper.
- Every spawned runtime is contained in a Unix process group or a Windows kill-on-close Job Object.
- The wire surface is the seven sent request methods and four modeled notifications recorded in the wire spec; there is no mid-turn cancellation RPC, no settings/plugin/approval surface, and no restart supervisor.

## Where it lives

- Implementation: `src/lib.rs`, `src/api.rs`, `src/runtime.rs`, `src/platform.rs`, `src/client/`, `src/protocol.rs`, `src/transport.rs`.
- Specs: [`../runtime/dsh-runtime-launch-contract.md`](../runtime/dsh-runtime-launch-contract.md), [`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md), [`../runtime/dsh-runtime-process-lifecycle.md`](../runtime/dsh-runtime-process-lifecycle.md).
- Tests: `tests/` integration suite and `tests/fixtures/`.

## Change obligations

Any change to the crate map, process ownership, the protocol surface, platform behavior, or the attached-DSH boundary MUST update this spec in the same change.
