# Specs: DSH web Remote attach contract

**Status:** Current (2026-12-27)
**Upstream basis:** `deepseek-harness` @ `a27af8b2726eccfcbdbffc1c79b5100248bb81bc` (`dsh-v0.4.0-rc.1`, 2026-12-27), re-verified line by line at that tag. Every upstream contract statement below cites `path:line` at that tag; the previous basis (`dsh-v0.3.0-rc.4` = `22a53e17f6b4`) was byte-compared against the published `@deepseek-ai/dsh` package sources.
**Normative language:** `MUST` / `MUST NOT` are contract; `SHOULD` is strong guidance that a deviation must justify.

## Scope

The upstream **web** Remote API surface consumed by this crate's optional `attach` feature (`src/attach.rs`, off by default), and the obligations that follow for `AttachClient` (governed by [ADR: optional web Remote attach](../../adr/implemented/architecture/2026-12-21-optional-web-remote-attach.md)). This is a different surface from the owned SDK runtime's stdio JSON-RPC protocol, which is owned by [`dsh-sdk-wire-parity-surface.md`](dsh-sdk-wire-parity-surface.md); the crate map is in [`../architecture/overview.md`](../architecture/overview.md).

## Current state

### 1. Contract summary

`AttachClient` reads a running DSH **web** application over a loopback origin. It (1) exchanges a live launch token at `GET /connect` for a signed, authority-bound API cookie, (2) opens the authenticated `/api/remote.mux` WebSocket with that cookie and the base origin, (3) keeps that socket alive by continuously reading it and answering gateway `Ping` frames with `Pong`, (4) sends unary reads as HTTP `POST /api/<namespace>/<method>` envelopes, and (5) reads `session/follow` as logical streams multiplexed over the WebSocket. The cookie is revoked when the socket closes, so the heartbeat loop is a correctness requirement, not an optimization.

Only plain loopback `http://` origins are supported by this adapter (HTTPS/WSS listeners are deliberately out of scope until a certificate policy exists). The adapter does not mutate sessions, answer approvals, or manage settings/plugins.

**Re-verified 2026-12-27 at `dsh-v0.4.0-rc.1` (`a27af8b272`).** The attach contract is unchanged: `/connect` token exchange and cookie attributes, the `/api/remote.mux` upgrade and wire frames, `session/list` and `session/follow` argument shapes, and the WebSocket heartbeat defaults all still hold; only the cited line numbers moved, and §2-§5 now cite the new tag. The upstream `session/search` removal in `dsh-v0.4.0-rc.1` does not touch this adapter.

### 2. Authentication, cookie lifecycle, and endpoint pins

- **Launch-token exchange.** The route constant is `CONNECT_PATH = '/connect'` (`packages/client/connection/src/connect-protocol.ts:6-7`). It is registered as an exact anonymous route (`packages/host/authentication-token/src/index.ts:108-124`). `authorizeConnect` accepts only `GET /connect` with exactly one `token` query parameter and at most one `interactions` declaration; the adapter sends `interactions=none`. On success it writes HTTP **302** with `Location: ./api/remote.mux`, `Cache-Control: no-store`, `Referrer-Policy: no-referrer`, and one `Set-Cookie` carrying the signed API credential (`packages/host/authentication-token/src/browser-auth.ts:484-518`). A missing/incorrect token or method/path fails with **401** (`browser-auth.ts:500-503`).
- **API cookie.** The cookie name is `dsh-auth-` plus the unpadded base64url SHA-256 of the listener authority (`browser-auth.ts:22-24,189-191`). The cookie payload is version 2, carries `{authority, id, issuedAt, expiresAt}`, is audience-bound to that authority, and maps back to a live API Peer (`browser-auth.ts:508-515,564-570`; `packages/host/authentication-token/src/index.ts:84-86`). The adapter MUST return the cookie exactly as `name=value` pairs and MUST send it only to that same loopback origin (HTTP `Cookie` header and WebSocket upgrade `Cookie` header).
- **Revocation on socket close.** The API Peer exists on the `/api/remote.mux` upgrade; when that socket closes, errors, or is disposed, `apiPeers.delete(admittedPeer.id)` runs synchronously before Peer/stream cleanup (`packages/host/authentication-token/src/index.ts:153-189`). The cookie is therefore unusable for later HTTP calls after the socket dies (they answer 401). One socket lives per `AttachClient`; logical streams share it.
- **Client trust fence.** Upstream checks `Host` (loopback, bind address, or trustedHosts), rejects `Sec-Fetch-Site: cross-site`, and requires any `Origin` to equal the request authority (`packages/client/connection/src/api-request-trust.ts:113-143`). The adapter sends the base URL's `Origin` on the WebSocket and uses the base URL's host for all HTTP calls.
- **Adapter security obligations (local).** The base URL MUST be `http://` and resolve to `localhost` or a loopback IP literal, with no userinfo; a base URL carrying a username or password is rejected with `AttachError::Config` before `/connect` is requested. `AttachConfig.token` MUST NOT be empty. The HTTP client MUST bypass environment/system proxies (`no_proxy`) and MUST NOT follow redirects automatically; `/connect`'s `Location` is resolved by the adapter and MUST stay on the same loopback host, port, and scheme family as the base URL (no userinfo, no other host, no `https`/`wss`). Transport errors MUST strip the request URL before being stored or formatted so the launch token in `/connect?token=...` cannot leak through `Display`, `Debug`, or the error source chain. `AttachConfig` and `AttachClient` `Debug` MUST redact the token and cookie respectively.

### 3. Unary Remote calls (`session/list`)

- **HTTP envelope.** The Gateway intercepts the shared `/api` RPC channel (`packages/api/gateway/src/index.ts:262-267`). The browser client posts to `<channel>/<endpoint>` with `POST`, `content-type: application/json`, and a `ClientRequest` body `{type:'client-request', rpcId, method, payload}` (`packages/client/connection/src/client/rpc.ts:37-55`; envelope types `packages/client/connection/src/rpc.ts:79-92`). The response is a `ServerResponse` `{type:'server-response', rpcId, result}`, where `result` is `{ok:true, value?}` or `{ok:false, error:{code, message, details}}` (`rpc.ts:26-36,88-92`; parsing `client/rpc.ts:138-175`). `rpcId` MUST be echoed; a mismatch is a protocol error.
- **Remote payload.** `payload` MUST be a plain object with exactly one own key, `args`, whose value is a plain object (`packages/api/gateway/src/index.ts:1245-1266`). Keys of `args` are the Remote method's parameter names, validated exactly (`index.ts:784-785`).
- **`session/list` request.** The namespace is `session` (`packages/api/session-controller/src/index.ts:129`); `@Remote('list')` takes one parameter named `_request` of `SessionListRequest` (`index.ts:226-231`). The adapter therefore sends `payload: {args: {"_request": {}}}`. `SessionListRequest` currently has only an optional `cursor`, so `{}` stays valid as fields are added (`packages/api/session-controller/src/types.ts:198-200`).
- **`session/list` result.** `SessionListValue` is `{items: SessionSummary[]}` (`types.ts:203-205`); the adapter models the documented summary fields (`types.ts:100-112`) and tolerates missing optional/defaulted fields. HTTP 401 is an authentication error; a non-2xx is an HTTP error; a Remote failure is `AttachError::Remote`.

### 4. Multiplexed WebSocket streams (`session/follow`)

- **Route.** The exact upgrade path is `REMOTE_STREAM_MUX_PATH = '/api/remote.mux'` (`packages/api/gateway/src/stream-protocol.ts:8`), registered with `auth: 'required'` (`packages/api/gateway/src/index.ts:286-293`).
- **Wire frames.** Client-to-server logical stream messages are `{type:'open', streamId, endpoint, payload}`, `{type:'item', streamId, value?}`, `{type:'end', streamId}`, and `{type:'cancel', streamId}` (`stream-protocol.ts:236-245`). Server-to-client messages are `{type:'item', streamId, value?}`, `{type:'error', streamId, error:{code,message,details}}`, and `{type:'end', streamId}` (`stream-protocol.ts:255-258`). `streamId` is chosen by the client; multiple logical streams share one socket and are independent. `cancel` stops only that logical stream; the socket and other streams stay live.
- **`session/follow` request.** `@Remote({mode:'stream'})` takes one parameter named `request` (`packages/api/session-controller/src/index.ts:456-459`). `SessionFollowRequest` is `{address: SessionAddress, activate?: boolean, assistantStream?: true, maxMessages?: number, turnWindow?: …}` (`packages/api/session-controller/src/types.ts:466-472` and inherited `SessionPageRequest`). The adapter sends `payload: {args: {request: {address: {kind:'session', sessionId}, maxMessages?, assistantStream?}}}`. `assistantStream` is emitted only when true (the upstream type is the literal `true`); omission is the false form. The adapter sends `activate` absent (passive read) and never mutates.
- **`session/follow` frames.** Upstream's frame union is the opening `snapshot` (header, cursor, records, hasMore, projections, optional assistantStream baseline) followed by durable `SessionEventEntry` frames and opted-in `assistant-stream` frames (`types.ts:533-545`). The adapter yields each `item.value` as raw JSON; `end` yields `Ok(None)`; a stream `error` yields `AttachError::Remote`. The first item is normally the `snapshot`.
- **Adapter concurrency obligations.** `follow_session(&self)` and `list_sessions(&self)` MUST be callable while follow handles are live and while another follow is opening. Each `FollowHandle` owns its own receiver; it MUST NOT borrow the client mutably. Each stream's receiver MUST be bounded (256 frames): when `try_send` reports full, the mux task removes and cancels only that logical stream, marks its handle failed with `AttachError::StreamLagged`, and keeps reading the socket so heartbeats and other streams are not blocked. Dropping a live handle MUST enqueue a `cancel` frame; `cancel(self)` consumes the handle and reports a failure to send. Server `end`/`error` removes the stream and stops routing further frames to it. `cancel(self)` after `next()` observed a clean `end` (or after lag cancellation) is a no-op and MUST NOT send a redundant `cancel` frame.

### 5. WebSocket heartbeat (must be answered while idle)

- The Gateway's default heartbeat interval is **2,000 ms** (`DEFAULT_WEBSOCKET_HEARTBEAT_INTERVAL_MS = 2_000`, `packages/api/gateway/src/index.ts:155,231`), passed to the mux server (`index.ts:271-281`).
- Every interval the mux server walks open sockets: it reads the socket's missed count, terminates the socket when the count is already `MAX_MISSED_HEARTBEATS = 2` (`packages/api/gateway/src/stream-server.ts:42,140-147`), otherwise increments the count and calls `socket.ping()` (`stream-server.ts:148-152`). A received `pong` resets the count (`stream-server.ts:199`). With the defaults, a client that stops reading/answering can be terminated after roughly two intervals (~4 s) even with an otherwise idle logical stream.
- Because the cookie is revoked when the socket closes (§2), the adapter MUST run a background task that continuously reads the socket for its whole lifetime, answers every `Ping` with a `Pong`, dispatches text frames to the matching stream, and handles Close/error/EOF by failing all live streams. Callers MUST NOT be required to poll `FollowHandle::next` for the connection to stay alive. The adapter's `mux_task` in `src/attach.rs` is that task.
- The adapter also provides `AttachClient::close(&mut self)`: it sends a WebSocket Close frame, flushes it, and waits for the background task to stop (bounded by `request_timeout`, else five seconds; a timeout aborts the task). Dropping the client sends a best-effort shutdown command that closes the socket; it does not block. The mux task bounds its Close send plus flush with a short two-second timeout so a stalled peer cannot leak the background task after the client is dropped. `AttachClient` is unusable after `close` (`AttachError::Closed`).
- The adapter bounds `/connect`, the WebSocket handshake, unary calls, and graceful close by `AttachConfig::request_timeout` when set; opening a follow stream (`follow_session`) is not bounded by it. A timed-out operation is `AttachError::Timeout { operation, source? }`; other transport failures keep their source in `AttachError::Http` / `AttachError::WebSocket`.

### 6. Public surface obligations

- `AttachError`, `AttachConfig`, `FollowOptions`, and `SessionSummary` are `#[non_exhaustive]`; `AttachConfig` has `new` / `with_request_timeout`, and `FollowOptions` has `Default` plus `with_assistant_stream` / `with_max_messages`. `AttachError::StreamLagged { capacity }` identifies a follow stream cancelled because its bounded buffer overflowed, while `Closed` is reserved for explicit client close/shutdown and an unexpected socket end is `WebSocket`.
- `AttachClient` and `FollowHandle` implement `Debug`; the client's debug never contains the cookie, and `AttachConfig`'s never contains the token.
- Fallible public async methods document `# Errors`: `connect`, `list_sessions`, `follow_session`, `FollowHandle::next`, `FollowHandle::cancel`, and `AttachClient::close`.

### 7. Tests

- `tests/attach_mock.rs` is the default-off local suite (`cargo test --features attach`): it starts loopback mock HTTP + WebSocket servers and covers the token exchange (302 + cookie), 401 refusal, non-loopback/empty-token rejection, base-URL userinfo rejection before any `/connect` request, cross-origin `Location` rejection, token redaction in transport errors, `session/list` success/401/Remote error, `session/follow` snapshot/event/clean end and stream error, concurrent follows plus `list_sessions`, drop-cancel and consuming cancel, cancel-after-end no-op, bounded-buffer overflow cancelling only the lagging stream while the client stays usable, pending-`next` wakeups on client close and server socket close, Ping/Pong keepalive while idle with a server that terminates after two missed heartbeats, `close` idempotence, drop-closes-socket, and the handshake timeout bound.
- `tests/web_attach.rs` is the environment-gated live check (`DSH_WEB_ATTACH_URL` + `DSH_WEB_ATTACH_TOKEN`, optional `DSH_WEB_ATTACH_SESSION_ID`) and skips explicitly when the environment is absent or the running harness reports no sessions. It never prefers a downstream project name.
- The default-feature CI gates remain in place; separate `--features attach` build/clippy/test steps run alongside them.

## Invariants

- The default build (`default = []`) contains no web transport dependencies or `attach` symbols; the stdio `DeepSeekHarness` and its sent method set are unchanged by this feature.
- `AttachClient` MUST keep the `/api/remote.mux` socket alive with a background read loop that answers pings without caller polling.
- The launch token MUST only travel in `/connect`'s query; the API cookie MUST only travel to the same loopback origin; neither MAY appear in `Debug`/error text or be written to disk.
- A `/connect` `Location` that leaves the base loopback origin MUST be refused before connecting the WebSocket.
- `session/list` / `session/follow` argument names and envelopes MUST match the upstream pins in §3-4; additive upstream fields should stay tolerated.
- Any upstream web-API change that alters these anchors MUST re-verify this spec at the new upstream tag and update it in the same change.

## Where it lives

- Adapter: `src/attach.rs` (behind `#[cfg(feature = "attach")]`, re-exported from `src/lib.rs`).
- Tests: `tests/attach_mock.rs` (local mock suite), `tests/web_attach.rs` (environment-gated live check).
- Architecture & decision: [`../architecture/overview.md`](../architecture/overview.md) § Attach adapter, [ADR: optional web Remote attach](../../adr/implemented/architecture/2026-12-21-optional-web-remote-attach.md).

## Change obligations

Any change to the attach wire contract, connection and security checks, stream multiplexing or lifecycle, heartbeat handling, timeout coverage, or the public `AttachClient` surface MUST update this spec in the same change.
