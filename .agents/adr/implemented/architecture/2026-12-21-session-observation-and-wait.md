# ADR: Expose passive session observation and session/wait on the SDK wire surface

Status: implemented — enables passive session observation and waiting without prompting while keeping concurrency lock-free and wait timeouts aligned with `Session::run`.
Date: 2026-12-21

## Problem

Consumers building session-control hosts need to inspect a session id, observe notifications for a session tree (including before `resume_session`), and wait for an existing SDK-owned session tree to stay idle without sending a prompt or starting a turn.

Previously, the crate froze its outbound JSON-RPC method set at six methods (`initialize`, `session/prompt`, `session/resume`, `session/working-directory/get`, `session/working-directory/set`, and `shutdown`) and left `session/wait` unwrapped to mirror the public Python and TypeScript reference SDKs (`dsh-sdk-wire-parity-surface.md` §1, §2, §8). Wrapping a blocking wait RPC also forces two API contract choices:

- **Concurrency and subscription synchronicity:** an outer `tokio::sync::RwLock<HarnessClient>` on `DeepSeekHarness` would be redundant if low-level session helpers take `&self`, and would force `subscribe` / `subscribe_session_tree` into an `async fn` public signature even though subscribing to a `tokio::sync::broadcast::Sender` is synchronous.
- **Timeout semantics:** applying `Config::request_timeout` / `ClientTimeouts::request_timeout` to `session/wait` would abort legitimate long waits whenever callers configure a short timeout to guard ordinary RPCs, conflicting with `Session::run`'s unbounded receipt and idle waits.

## Decision

The crate adopts four coupled contract decisions:

1. **Seven outbound JSON-RPC methods with deliberate `session/wait` parity divergence.** The crate expands its outbound method set from six to seven by wrapping upstream `session/wait` as `HarnessClient::wait_for_session` and `Session::wait`. `session/query`, `approval/request`, and `user-question/ask` remain unwrapped non-goals. Wrapping `session/wait` is recorded as a deliberate divergence from the Python and TypeScript reference SDKs in `dsh-sdk-wire-parity-surface.md` (§1, §2, §7.8, §8), `src/lib.rs`, and the README pair.
2. **Synchronous passive observation on the high-level API.** `Session::id`, synchronous `Session::subscribe`, and synchronous `DeepSeekHarness::subscribe_session_tree` expose the existing session-tree broadcast subscription without sending a prompt or creating a session, accepting ids not yet opened by the runtime so callers can subscribe before `resume_session`.
3. **Direct `HarnessClient` ownership and `&self` concurrency.** `DeepSeekHarness` owns `HarnessClient` directly with no outer `Mutex` or `RwLock`, and the low-level session request helpers (`session_prompt`, `resume_session`, `wait_for_session`, `get_working_directory`, `set_working_directory`) take `&self`. Ordinary `&self` requests run concurrently and interleave at the internal stdin write mutex before waiting on their own oneshot or subscription channels, while `&mut self` on `close` / `close_with` statically guarantees exclusive access and keeps subscription creation synchronous.
4. **Unbounded `session/wait` timeout semantics.** `HarnessClient::wait_for_session` bypasses `ClientTimeouts::request_timeout` (and therefore `Config::request_timeout`), matching `Session::run`'s unbounded receipt and idle waits. Callers needing a local deadline wrap the call in `tokio::time::timeout`, which bounds only the local wait and not the runtime's work.

## Alternatives considered

1. **Keep six methods and push callers onto raw `HarnessClient::request("session/wait", ...)`.** Rejected because it breaks high-level `DeepSeekHarness` / `Session` encapsulation and forces callers to drop down to the low-level client (bypassing `DeepSeekHarness` ownership and typed doc contracts) just to observe and wait on a session.
2. **Wrap `DeepSeekHarness.client` in `tokio::sync::RwLock`.** Rejected because the low-level session request helpers already take `&self` and `close` / `close_with` take `&mut self`, so an outer `RwLock` adds lock overhead and runtime contention points for no safety gain while forcing `subscribe` and `subscribe_session_tree` into an unnecessary, breaking-to-revert `async fn` public API.
3. **Bound `session/wait` by `Config::request_timeout`.** Rejected because it conflates short control-RPC protection with long-running turn-completion waits, breaking callers who set a short `request_timeout` while expecting `Session::wait` to match `Session::run`'s unbounded idle wait.

## Consequences

- **Ongoing drift-audit obligation:** upstream drift checks now track seven outbound request methods rather than six; `session/wait` must be re-verified alongside the reference-SDK methods even though neither reference SDK exposes it publicly.
- **Minor downstream friction on `&self` relaxation:** relaxing low-level `HarnessClient` session helpers from `&mut self` to `&self` is backwards-compatible, though downstream callers compiled with `-D warnings` that held a `let mut client` solely for those calls may observe an `unused_mut` warning.
- **Documentation and spec parity:** the wire spec (`dsh-sdk-wire-parity-surface.md`), architecture overview (`overview.md`), crate-level rustdoc (`src/lib.rs`), and bilingual README pair must remain aligned on the seven-method surface, synchronous subscription API, lock-free `&self` concurrency, and unbounded `session/wait` timeout contract.
- **No wire-level cancellation:** wrapping `session/wait` does not add cancellation; a `tokio::time::timeout` around `Session::wait` abandons only the local wait while the runtime keeps executing until idle or close.
