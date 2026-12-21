---
category: Added
---
- Add passive session observation to the high-level API: `Session::id()`, synchronous `Session::subscribe()`, and synchronous `DeepSeekHarness::subscribe_session_tree(root)` return the same `NotificationSubscription` used by `Session::run` without sending a prompt.
- Add `Session::wait()` and `HarnessClient::wait_for_session()` for the runtime's `session/wait` request, which observes an already-existing SDK-owned session and rejects an unknown id. `session/wait` is intentionally unbounded by `request_timeout` (matching `Session::run`'s unbounded waits); callers wanting a deadline wrap the call in `tokio::time::timeout`.
- Document the seven-method SDK wire surface, including `session/wait`, in the public READMEs, crate-level docs, and the wire-parity specification.
- Allow concurrent session observation and prompting without an outer lock on `DeepSeekHarness`: `DeepSeekHarness` owns `HarnessClient` directly, ordinary `&self` requests interleave at the internal stdin write mutex (while `close`/`close_with` take `&mut self`), and the low-level session request helpers are relaxed from `&mut self` to `&self`.
