---
category: Added
---
- Add passive session observation to the high-level API: `Session::id()`, `Session::subscribe()`, and `DeepSeekHarness::subscribe_session_tree(root)` return the same `NotificationSubscription` used by `Session::run` without sending a prompt.
- Add `Session::wait()` and `HarnessClient::wait_for_session()` for the runtime's `session/wait` request, which observes an already-existing SDK-owned session and rejects an unknown id.
- Document the seven-method SDK wire surface, including `session/wait`, in the public READMEs and the wire-parity specification.
- Allow concurrent session observation and prompting: `Session::wait()` and the other session request helpers share the harness read path, so a pending wait no longer blocks another session's requests; the low-level session request helpers take `&self`.
