# Specs: architecture overview

## Scope

The map of the crate: what exists today, how a host owns a runtime, and the optional **attach to a running DSH web application** adapter. It leaves the normative details to the sibling specs: the process layer in [`../runtime/dsh-runtime-process-lifecycle.md`](../runtime/dsh-runtime-process-lifecycle.md), the launch/home contract in [`../runtime/dsh-runtime-launch-contract.md`](../runtime/dsh-runtime-launch-contract.md), the stdio wire contract in [`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md), and the web Remote attach contract in [`../api/dsh-web-remote-attach.md`](../api/dsh-web-remote-attach.md).

## Current state

### What this crate is — and is not

`deepseek-harness-sdk` is a Rust client for the **SDK runtime**: a `dsh` CLI
process booted under a named profile that speaks newline-delimited JSON-RPC 2.0
over stdio. The crate can resolve the launch, own the child process, talk the
protocol, and expose typed high-level turns and low-level notifications.

It is not the DSH desktop application, and the default build does not speak
any web application API. It cannot list, resume, cancel, or inspect sessions
that a user created in a DSH window, and it cannot manage that installation's
settings or plugins.

With the optional **`attach`** Cargo feature (off by default), the crate also
ships [`AttachClient`](../../../src/attach.rs): a separate adapter for a
running DSH **web** application over its loopback HTTP Remote API. The default
build keeps its stdio-only surface, and the feature never changes what
`DeepSeekHarness` means.

Two product modes are therefore separate:

| Mode | Status | Owns the process? | Transport |
|---|---|---|---|
| **Owned runtime** (headless sdk profile) | Current | Yes | stdio JSON-RPC 2.0 |
| **Attached DSH web app** (the app the user already runs) | Optional `attach` feature | No | HTTP Remote calls + `/api/remote.mux` WebSocket |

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

### Attach adapter (optional `attach` feature)

The attach adapter is a separate client, not a change of meaning for
`DeepSeekHarness` (governed by
[ADR: optional web Remote attach](../../adr/implemented/architecture/2026-12-21-optional-web-remote-attach.md)):

1. **Authentication.** `AttachClient::connect` takes the running web harness's
   loopback origin and its launch token, exchanges the token at `/connect` for
   an API cookie, and opens the `/api/remote.mux` WebSocket. The token is used
   only in that exchange and is never written to disk; `AttachConfig` redacts it
   in `Debug`. Only plain `http://` loopback origins with no userinfo and a
   non-empty token are accepted (userinfo and empty tokens are rejected before
   `/connect` is sent); a TLS listener is deliberately outside this adapter's
   surface. The HTTP client bypasses proxies, does not follow redirects, and
   only connects the Mux WebSocket after the resolved `Location` is verified to
   stay on the same loopback host and port. The token is stripped from transport
   error text and sources. `request_timeout` bounds `/connect`, the WebSocket
   handshake, unary calls, and graceful close (opening or reading a follow
   stream is not bounded by it).
2. **Multiplexed session reads and heartbeat.** A background mux task owns the
   single authenticated WebSocket and continuously reads it, answering the
   Gateway's `Ping` frames with `Pong` even while the caller is idle (the
   Gateway pings every 2 s by default, terminates after two missed heartbeats,
   and revokes the API cookie when the socket closes). It routes logical
   stream frames by `streamId` to bounded 256-frame per-stream channels using
   `try_send`; if a consumer falls behind, only that lagging stream is removed,
   cancelled, and failed with `AttachError::StreamLagged`, keeping heartbeats
   and sibling streams responsive. `AttachClient::list_sessions` calls the web
   `session/list` Remote method. `AttachClient::follow_session(&self)` opens
   the `session/follow` Remote stream, with `FollowOptions` choosing whether
   the web client's assistant streaming frames are requested and how many
   messages the opening snapshot carries. Follow handles do not borrow the
   client: several follows can stay open while unary calls or more opens run.
   `FollowHandle::next` yields raw `serde_json::Value` frames and wakes with
   `AttachError::Closed` or `AttachError::WebSocket` when the client closes or
   the socket terminates; dropping a live handle enqueues a `cancel`, and
   `FollowHandle::cancel(self)` consumes the handle (a no-op after a clean end
   or lag cancellation). `AttachClient::close(&mut self)` sends a WebSocket
   Close frame and waits for the task to stop; dropping the client sends a
   best-effort shutdown whose Close write plus flush is bounded to two seconds
   so a stalled peer cannot leak the task. Public config, options, error, and
   summary types are `#[non_exhaustive]`; `AttachClient` and `FollowHandle`
   implement `Debug` with the cookie redacted, and transport errors keep their
   source while exposing typed `Timeout`, `Closed`, and `StreamLagged`
   variants.
3. **Scope.** The adapter closes the API socket when the `AttachClient` drops.
   It does not mutate sessions, answer approvals, or resolve settings and
   plugins; those remain future application-API work. The owned runtime's
   stdio protocol and its sent method set are unchanged.

The upstream endpoint, envelope, heartbeat, cookie-lifecycle, and security
pins are recorded in [`../api/dsh-web-remote-attach.md`](../api/dsh-web-remote-attach.md).
The adapter is behind the `attach` Cargo feature; the default build keeps the
stdio client's dependency graph. `tests/attach_mock.rs` is the local loopback
mock HTTP + WebSocket suite (run with `cargo test --features attach`) covering
the token exchange, security checks, list/follow, concurrency, cancel/drop,
heartbeat, and close; `tests/web_attach.rs` is the environment-gated live check
(`DSH_WEB_ATTACH_URL` + `DSH_WEB_ATTACH_TOKEN`, optional
`DSH_WEB_ATTACH_SESSION_ID`) and skips explicitly when no web harness is
running. CI runs both the default-feature and `--features attach` gates.

### Deliberate limits

- No runtime installation, discovery, download, or bundling.
- No mid-turn cancellation RPC on the stdio protocol; forced close is
  process-level, not turn-level.
- No version negotiation; the runtime must match the documented protocol.
- No session list, settings, plugin management, or approvals on the stdio
  protocol. The optional `attach` feature adds web `session/list` and
  `session/follow` reads only.
- No protocol client-directed request handling; server requests are answered
  `-32601` by design.
- No attach to the DSH desktop application; the optional adapter speaks only
  the web profile's loopback Remote API.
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

- The default crate speaks the SDK stdio JSON-RPC 2.0 protocol and owns its headless SDK-profile runtime; it does not speak the DSH desktop/web application API or attach to an already-running DSH. The optional `attach` feature adds the separate `AttachClient` web adapter without changing `DeepSeekHarness` or the stdio method set.
- The optional `attach` adapter keeps its `/api/remote.mux` socket alive with a background read loop that answers gateway heartbeats without caller polling; its wire surface, cookie lifecycle, and security pins are owned by `api/dsh-web-remote-attach.md`.
- The crate never downloads, bundles, installs, discovers, or vendors a runtime; runtime acquisition stays bring-your-own.
- The crate contains no `unsafe` code; Windows Job ownership stays behind the safe `win32job` wrapper.
- Every spawned runtime is contained in a Unix process group or a Windows kill-on-close Job Object.
- The wire surface is the seven sent request methods and four modeled notifications recorded in the wire spec; there is no mid-turn cancellation RPC, no settings/plugin/approval surface, and no restart supervisor.

## Where it lives

- Implementation: `src/lib.rs`, `src/api.rs`, `src/attach.rs` (behind `#[cfg(feature = "attach")]`), `src/runtime.rs`, `src/platform.rs`, `src/client/`, `src/protocol.rs`, `src/transport.rs`.
- Specs: [`../runtime/dsh-runtime-launch-contract.md`](../runtime/dsh-runtime-launch-contract.md), [`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md), [`../api/dsh-web-remote-attach.md`](../api/dsh-web-remote-attach.md), [`../runtime/dsh-runtime-process-lifecycle.md`](../runtime/dsh-runtime-process-lifecycle.md).
- ADRs: [`../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md`](../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md), [`../../adr/implemented/architecture/2026-12-21-optional-web-remote-attach.md`](../../adr/implemented/architecture/2026-12-21-optional-web-remote-attach.md).
- Tests: `tests/` integration suite and `tests/fixtures/`.

## Change obligations

Any change to the crate map, process ownership, the protocol surface, platform behavior, or the attached-DSH boundary MUST update this spec in the same change.
