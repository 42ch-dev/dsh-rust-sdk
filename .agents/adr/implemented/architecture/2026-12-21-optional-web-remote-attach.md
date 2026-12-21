# ADR: Add an optional loopback web Remote attach adapter

Status: implemented — enables read-only observation of a running DSH web application behind an opt-in Cargo feature without altering `DeepSeekHarness` or the default stdio dependency graph.
Date: 2026-12-21

## Problem

`deepseek-harness-sdk` owns a headless `sdk`-profile runtime over stdio JSON-RPC 2.0 (`DeepSeekHarness` / `HarnessClient`). Companion hosts also need to list and follow sessions created in a **DSH web application** that the user already has running. Those sessions live in a separate process speaking the web application's authenticated HTTP Remote API and `/api/remote.mux` WebSocket rather than the stdio SDK protocol.

Adding web-application attach inside the same repository introduces three architectural tensions:

- **Dependency and surface isolation:** HTTP and WebSocket client stacks add substantial transitive dependencies (`Cargo.toml` / `Cargo.lock`) that stdio-only consumers should never pay for or observe.
- **Transport lifecycle and backpressure:** Upstream's web Gateway sends WebSocket `Ping` frames every two seconds by default, terminates sockets after two missed heartbeats, and synchronously revokes the API cookie when `/api/remote.mux` closes. A passive socket that only reads while the caller polls a stream loses its credential within seconds of idling; conversely, an unbounded per-stream queue lets a slow token-streaming consumer grow memory without limit or stall heartbeats.
- **Loopback security boundary and API evolution:** Exchanging a live launch token over plain HTTP requires strict loopback/same-origin enforcement, proxy bypass, and token/cookie redaction, while the upstream web Remote API evolves faster than the frozen stdio SDK surface.

## Decision

The crate adopts five coupled architectural decisions:

1. **Opt-in `attach` Cargo feature with a separate `AttachClient` surface.** Web attach lives in `src/attach.rs` behind the default-off `attach` feature (`default = []` in `Cargo.toml`). The default build carries zero web transport dependencies and keeps `DeepSeekHarness`, `HarnessClient`, and the seven-method stdio wire contract unchanged.
2. **Background mux task with heartbeat keepalive, non-borrowing handles, and bounded per-stream buffers.** `AttachClient::connect` spawns a background `mux_task` that owns the authenticated `/api/remote.mux` WebSocket for its lifetime, continuously answers `Ping` with `Pong` even while the caller is idle, and demultiplexes logical streams by `streamId`. `follow_session(&self)` returns a non-borrowing `FollowHandle` so multiple follows and `list_sessions(&self)` run concurrently. Each stream uses a bounded 256-frame channel dispatched with `try_send`; on overflow only the lagging stream is removed, cancelled, and surfaced as `AttachError::StreamLagged`, keeping heartbeats and sibling streams responsive. Dropping a handle cancels its logical stream; `cancel(self)` consumes the handle (and is a no-op after a clean end or lag); `close(&mut self)` performs graceful shutdown and `mux_task` bounds its Close write plus flush to two seconds so `Drop` cannot leak the task against a stalled peer.
3. **Plain loopback `http://` security boundary only.** `AttachClient::connect` accepts only loopback `http://` base URLs with no userinfo and a non-empty token, bypasses environment/system proxies (`no_proxy`), disables automatic redirects, verifies that `/connect`'s resolved `Location` stays on the same loopback host, port, and plain scheme family, strips request URLs from transport errors, and redacts the token and cookie in `Debug`. TLS web listeners are deliberately excluded until a certificate policy and TLS stack decision exist.
4. **Explicit timeout scope and `#[non_exhaustive]` library types.** `AttachConfig::request_timeout` bounds `/connect`, the WebSocket handshake, unary calls, and graceful `close`, while opening or reading a follow stream is intentionally unbounded. `AttachConfig`, `FollowOptions`, `SessionSummary`, and `AttachError` are `#[non_exhaustive]` with builder helpers and source-preserving transport error variants so additive upstream web-API fields do not force breaking releases.
5. **Read-only scope pinned by a dedicated spec and dual-feature CI.** The adapter wraps only `session/list` and `session/follow` (no session mutations, approvals, settings/plugins, or desktop-app attach). Upstream web Remote anchors are maintained in `.agents/specs/api/dsh-web-remote-attach.md` separately from the stdio wire spec, verified by a local loopback mock HTTP/WebSocket suite (`tests/attach_mock.rs`) and dual default + `--features attach` CI gates.

## Alternatives considered

1. **Merge web attach into `DeepSeekHarness` / `HarnessClient`.** Rejected because the two modes have incompatible process ownership, transports, authentication, and capabilities; conflating them would distort `DeepSeekHarness`'s owned-runtime semantics and leak web transport dependencies into the default build.
2. **Ship a separate companion crate immediately.** Rejected for this read-only surface because keeping `attach` as a default-off feature in the same workspace avoids duplicating release/CI infrastructure while preserving zero dependency cost for default consumers; the separate `AttachClient` module boundary still allows extraction later if the web-control surface grows substantially.
3. **Drive the WebSocket directly inside `FollowHandle::next` without a background task.** Rejected because upstream's two-second Ping heartbeat and cookie-revocation-on-close rule cause idle clients to be disconnected and invalidated within seconds, while mutably borrowing the client prevents concurrent `list_sessions` and multi-session follows.
4. **Use unbounded per-stream queues or block `mux_task` on slow receivers.** Rejected because unbounded queues risk unbounded memory growth under token-granularity `assistantStream` frames, whereas awaiting a full receiver inside `mux_task` would stall gateway `Ping`/`Pong` responses and kill the whole connection.
5. **Support HTTPS/WSS web listeners in the initial adapter.** Rejected because TLS support requires choosing a TLS backend, root/self-signed certificate trust policy, and TLS-specific cookie handling that are unnecessary for plain loopback web harnesses.

## Consequences

- **Second upstream contract to track:** upstream web Remote API changes (`session/list`, `session/follow`, `/connect`, `/api/remote.mux` framing and heartbeat) require re-verifying `.agents/specs/api/dsh-web-remote-attach.md` independently of the stdio wire spec.
- **Additional lockfile and CI maintenance:** although default consumers compile no web crates, the repository's `Cargo.lock` and CI matrix maintain and test the optional HTTP/WebSocket dependency set (`--features attach`).
- **Narrow, explicit feature boundary:** session mutations, mid-turn cancel, approvals, TLS listeners, and desktop-application attach remain out of scope and require their own future decisions before expanding `AttachClient`.
- **Clean separation preserved:** default users continue to depend on a small stdio-only SDK with unchanged `DeepSeekHarness` behavior, while web-attach consumers get an opt-in, heartbeat-safe, mock-tested client in the same crate.
