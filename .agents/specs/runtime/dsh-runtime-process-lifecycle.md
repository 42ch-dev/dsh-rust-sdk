# Specs: DSH runtime process lifecycle and observation

**Status:** Frozen (2026-12-19)
**Normative language:** `MUST` / `MUST NOT` are contract; `SHOULD` is strong guidance that a deviation must justify.

## Scope

API shape and cross-platform behavior for runtime process ownership, status and exit observation, stderr capture, forced close, and server identity. It leaves out the wire protocol ([`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md)), the launch/home contract ([`dsh-runtime-launch-contract.md`](dsh-runtime-launch-contract.md)), and the crate-level map ([`../architecture/overview.md`](../architecture/overview.md)); §8 lists the non-goals.

## Current state

### 1. Context

The crate already owns the runtime child it starts and a close ladder that
reaps the direct child. An embedding desktop application also needs to:

- know the runtime's PID and whether it is still running;
- wait for an exit without polling the protocol client;
- read the last stderr lines and follow stderr live;
- stop a runtime that will not answer `shutdown` without waiting for every
  graceful tier;
- report which runtime version answered `initialize`; and
- ensure descendants of the runtime (shells, tools, PTY helpers) do not
  outlive the client.

The existing public structs (`Config`, `LaunchSpec`) have public fields, so
adding required fields to them would break every struct-literal consumer. The
lifecycle surface is therefore additive and centered on a cloneable observer.

### 2. Observer API

1. The crate MUST expose a cloneable `ProcessMonitor` obtained from
   `HarnessClient::process_monitor()` and `DeepSeekHarness::process_monitor()`.
   Each clone observes the same runtime.
2. `ProcessMonitor` MUST NOT hold the protocol client lock. It MUST remain
   usable after `close()` and after the client is dropped, so a supervisor can
   read the final state and stderr tail.
3. `ProcessMonitor` MUST expose:
   - `pid() -> u32`;
   - `status() -> ProcessStatus`;
   - `is_running() -> bool`;
   - `wait_for_exit() -> Result<ProcessExit, Error>`;
   - `stderr_tail() -> String`; and
   - `subscribe_stderr() -> StderrSubscription`.
4. `ProcessStatus` MUST be `Running` or `Exited(ProcessExit)`.
5. `ProcessExit` MUST carry `code: Option<i32>` and `success: bool`.
   `success` is true only for an unforced normal exit with code 0. A signal
   exit, an unobserved exit, and a client-forced termination are false — even
   if a Windows Job Object reports code 0 when it terminates the process.
6. `wait_for_exit()` MUST resolve immediately for an already-exited runtime,
   MUST be safe for multiple independent waiters, and MUST NOT require a
   protocol request. It MUST return `Err(Error::TransportClosed)` only if the
   lifecycle channel closes before a terminal state is recorded.
7. The terminal state MUST be recorded once and published to every waiter.
   The read loop, request fast-fail, close ladder, and unconditional teardown
   MUST all route through the same monitor transition rather than writing
   status fields independently.

### 3. Process ownership

1. On Unix, every spawned runtime MUST be made a process-group leader with
   `process_group(0)`. Graceful and forced close MUST signal the group, and the
   containment guard MUST send `SIGKILL` to the group on drop. This is
   best-effort for descendants that create a new process group or session.
2. On Windows, every spawned runtime MUST be assigned to a Job Object created
   with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Closing or dropping the Job
   handle MUST terminate every process associated with the job. A job
   assignment failure MUST fail the spawn after the child is started, and the
    child MUST be killed so no uncontained runtime is left behind. Assignment
   happens immediately after spawn (the child is not created suspended), so a
   descendant created in that short window can escape the job; Windows
   containment is therefore best-effort in the same sense as §3.1.
3. The containment guard MUST be released before the teardown tasks are
   joined, so a descendant holding a pipe cannot delay reaping.
4. `CREATE_NO_WINDOW` remains the default Windows spawn behavior. No public
   per-spawn console-window toggle is added by this contract; it would require
   a new launch-options surface rather than a change to existing public
   struct literals.

### 4. Close policies

1. The crate MUST expose `ClosePolicy::{Graceful, Forced}` and
   `close_with(policy)` on `HarnessClient` and `DeepSeekHarness`.
2. `close()` MUST be equivalent to `close_with(ClosePolicy::Graceful)`.
3. `Graceful` MUST run the existing ladder: bounded cooperative `shutdown`,
   stdin EOF, EOF grace, platform escalation, and reaping.
4. `Forced` MUST skip the cooperative `shutdown` request and every grace
   interval, terminate the runtime tree immediately (Unix process group /
   Windows Job Object), and still wait for the direct child to be reaped.
5. Both policies MUST be idempotent and MUST run the same unconditional
   teardown tail: resolve pending requests with `TransportClosed`, join or
   abort background tasks, and close notification and stderr producers.
6. A forced or escalated termination MUST mark the resulting `ProcessExit` as
   non-successful.

### 5. Stderr

1. The crate MUST keep the bounded 400-line captured tail for error
   diagnostics and expose it through `stderr_tail()`.
2. The crate MUST expose a bounded live `StderrSubscription`:
   - lines are delivered in capture order;
   - a slow subscriber may lose the oldest lines (`Lagged`), which is logged;
   - the retained tail remains the authoritative bounded capture; and
   - the stream closes on runtime exit, close, or client drop, after which
     `recv()` returns `Error::TransportClosed` with process diagnostics.
3. Live stderr is NOT a lossless audit log. A caller that needs the complete
   stream must add its own durable sink and must not block the stderr task.

### 6. Server identity

1. A successful low-level `initialize` MUST retain its `InitializeResult`'s
   `serverInfo`, exposed as `HarnessClient::server_info() -> Option<ServerInfo>`.
2. `DeepSeekHarness::start` MUST retain the same identity and expose it as
   `DeepSeekHarness::server_info() -> ServerInfo` (an owned snapshot, matching
   the owned return of the low-level accessor).
3. `serverInfo.name` validation remains unchanged. The version is diagnostic
   only; this contract adds no version negotiation.

### 7. Compatibility

- The new types and methods are additive. `Config` and `LaunchSpec` field sets
  are unchanged; no public struct-literal constructor gains a required field.
- Existing `close()` behavior is preserved as `Graceful`.
- Process-group and Job Object containment change what a close and a drop can
  reap: descendants in the runtime tree are now included. This is the intended
  behavioral change.

### 8. Non-goals and future work

- **No mid-turn cancellation RPC.** Forced close ends the runtime and all its
  sessions; it is not a per-turn cancel.
- **No attach to an already-running DSH application.** The crate continues to
  own a headless stdio runtime. Controlling a running DSH desktop/web process
  needs a separate application-API adapter, discovery, and authentication
  design; see [`../architecture/overview.md`](../architecture/overview.md).
- **No session listing, settings, plugin management, or approvals.** Those
  belong to the broader DSH application API, not this SDK runtime protocol.
- **No restart supervisor.** A caller can retain the monitor and start a new
  harness after exit; backoff, health checks, and restart policy stay in the
  embedding application.

## Invariants

- The crate owns every runtime it spawns: Unix runtimes lead a process group and Windows runtimes belong to a kill-on-close Job Object (§3).
- Containment is released after the direct child is reaped and before background tasks are joined (§3.3).
- `close()` equals `close_with(ClosePolicy::Graceful)`; `Forced` skips shutdown and every grace interval, terminates the tree, and still reaps the direct child; both are idempotent and run the same teardown tail (§4).
- `ProcessMonitor` never holds the client lock and stays usable after close or drop (§2).
- The terminal `ProcessExit` is recorded once and published to every waiter through the same transition; `success` is true only for an unforced normal exit with code 0, and forced or escalated termination is never success (§2.5, §2.7, §4.6).
- `serverInfo.name` validation is unchanged and `serverInfo.version` is diagnostic only (§6).

## Where it lives

- Implementation: `src/client/process.rs`, `src/client/close_ladder.rs`, `src/client/core.rs`, `src/client/read_loop.rs`, `src/platform.rs`, `src/api.rs`, `src/lib.rs`.
- Tests: `tests/process_lifecycle.rs`, `tests/fixtures/spawn_child.rs`, `tests/windows_launch.rs`.
- Sibling specs: [`dsh-runtime-launch-contract.md`](dsh-runtime-launch-contract.md), [`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md), [`../architecture/overview.md`](../architecture/overview.md).

## Change obligations

Any change to process ownership, close policies, `ProcessMonitor` / `ProcessStatus` / `ProcessExit`, stderr capture or streaming, or retained `serverInfo` MUST update this spec in the same change.
