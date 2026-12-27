# Specs: DSH SDK wire-parity surface

**Status:** Frozen (2026-09-08)
**Upstream basis:** `deepseek-harness` @ `c389f96bf3a9b6807cb71ed6bdad5849be0df6d8` (`dsh-v0.1.3-alpha.2-133-gc389f96bf3`, 2026-09-08), re-verified line by line on 2026-09-08. Every contract statement below cites `path:line` at that ref.
**Alignment baseline:** the **Python SDK** is the parity baseline (`python/sdk`); the **TypeScript SDK** is the design twin (`packages/sdk/client`). Where they disagree, the crate follows Python unless a divergence is recorded here (§7).
**Normative language:** `MUST` / `MUST NOT` are contract; `SHOULD` is strong guidance that a deviation must justify.

## Scope

Repo-level normative contract for the `deepseek-harness-sdk` wire surface — request methods, server notifications, content-block vocabulary, the `Config` / `RunResult` field set, defaults, and documented divergences from the reference clients. This page owns the wire and API-shape half; the launch/environment/home half lives in [`../runtime/dsh-runtime-launch-contract.md`](../runtime/dsh-runtime-launch-contract.md), runtime process ownership in [`../runtime/dsh-runtime-process-lifecycle.md`](../runtime/dsh-runtime-process-lifecycle.md), and the crate-level map in [`../architecture/overview.md`](../architecture/overview.md).

## Current state

### 1. Contract summary

**Reading note.** The dated paragraphs below are historical snapshots of the contract at each re-verification. Where they say the crate sends six methods or describe `session/wait` as unwrapped, that was true at that snapshot; the 2026-12-19 amendment and the single normative sent-method rule in §2 rule 1 supersede them.

**Amended 2026-10-17 (re-verified at `dsh-v0.2.1-rc.1`).** The SDK runtime speaks **newline-delimited JSON-RPC 2.0 over stdio** with **seven request methods** — `initialize`, `session/prompt`, `session/resume`, `session/wait`, `session/working-directory/get`, `session/working-directory/set`, `shutdown` (`packages/sdk/protocol/src/types.ts:145-153`) — and **four server-to-client notifications** (`:137-142`). The frozen basis (`c389f96bf3`) declared exactly three request methods (`packages/sdk/protocol/src/types.ts:106-119`); the four additions are recorded in §2 and §8. At that baseline the crate sent exactly **six** — `initialize`, `session/prompt`, `session/resume`, `session/working-directory/get`, `session/working-directory/set`, `shutdown`. Upstream's `session/wait` was deliberately not wrapped at that baseline, matching both reference SDKs, whose public surfaces expose only resume plus working-directory get/set (§8; Task 1 report D.1–D.3). The crate mirrored that set exactly at the time: no additional method strings, no additional notification names, and no client-directed request handling exposed as public API.

**Amended 2026-11-06 (re-verified at `dsh-v0.2.2-rc.1` = `66491b05e3f05ad35bcdd4f6cd7ed26041d9e3db`).** Upstream now declares **eight** request methods — the seven named above plus `session/query` (`packages/sdk/protocol/src/types.ts:210-219`; `session/query` at `:213`) — and **six** server-to-client notifications (`:193-207`). The crate still sends exactly the same **six** method strings and still models exactly four notification names: the additions are recorded in §2, §3 and §8, and none of them changes a crate obligation. `session/query` is declared upstream and is deliberately **not** sent by this crate (§7.7, §8).

**Amended 2026-12-06 (re-verified at `dsh-v0.2.3-alpha.4` = `da0d984253`, 2026-12-05).** The request and notification counts are unchanged — eight request methods (`packages/sdk/protocol/src/types.ts:216-225`) and six notifications (`:200-213`) — and the crate still sends the same six and models four. Two optional params were added: `session/prompt.timeZone` (`:71-77`) and `session/resume.permissionMode` (`:123-128`). The crate omits both, which stays valid. `session/resume` now rejects any key outside `sessionId`/`permissionMode` (`packages/sdk/server/src/server.ts:651-663`); because the crate sends only `sessionId`, its request remains accepted. `session/prompt` accepts the omitted `timeZone` and tolerates other extra keys, so its request is unchanged. No crate obligation changes.

**Amended 2026-12-12 (re-verified at `dsh-v0.3.0-rc.1` = `bb6cdc3826`, 2026-12-12).** `packages/sdk/protocol/src/**` and `packages/sdk/client/src/**` are byte-identical to `dsh-v0.2.3-alpha.4`, so the request and notification sets, their params, and the error mapping are unchanged; the crate sends the same six methods and models the same four notifications. The server-side changes are containment only (`working-directory` lookup per call, preset composition under the new `sdk-preset` profile), and the `sdk` profile still mounts both `working-directory` and `working-directory-context`, so `session/working-directory/get|set` keep answering. No crate obligation changes.

**Amended 2026-12-14 (re-verified at `dsh-v0.3.0-rc.2` = `3c8592f541`, 2026-12-14).** `packages/sdk/{protocol,client,server}/src/**`, `python/sdk`, and `apps/cli/src/**` are byte-identical to `dsh-v0.3.0-rc.1`, so the request and notification sets, their params, and the error mapping are unchanged; the crate sends the same six methods and models the same four notifications. No crate obligation changes.

**Amended 2026-12-16 (re-verified at `dsh-v0.3.0-rc.3` = `181d6850ad`, 2026-12-16).** `packages/sdk/{protocol,client,server}/src/**`, `python/sdk`, and `apps/cli/src/**` are byte-identical to `dsh-v0.3.0-rc.2`, so the request and notification sets, their params, and the error mapping are unchanged; the crate sends the same six methods and models the same four notifications. No crate obligation changes.

**Amended 2026-12-19 (session observation, deliberate).** Governed by [ADR: session observation and wait](../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md). The crate now sends **seven** methods, adding upstream's `session/wait` (`{sessionId}` → `{}`). It is exposed as `HarnessClient::wait_for_session` and `Session::wait` so a caller can wait for an existing SDK-owned session tree without sending a prompt. `session/wait` is intentionally unbounded by `request_timeout` (matching `Session::run`'s unbounded receipt and idle waits); callers needing a deadline wrap the call in `tokio::time::timeout`, which bounds only the local wait, not the runtime's work. Neither reference SDK wraps it, so this is a deliberate feature divergence; it is recorded here, in §7.8, and in §8. `session/query` remains deliberately unsent. No notification or other request changes.

**Amended 2026-12-27 (re-verified at `dsh-v0.4.0-rc.1` = `a27af8b2726eccfcbdbffc1c79b5100248bb81bc`, 2026-12-27).** `packages/sdk/protocol/src/**` is byte-identical to `dsh-v0.3.0-rc.3`, so upstream still declares eight request methods (`packages/sdk/protocol/src/types.ts:216-225`) and six server-to-client notifications (`:200-213`); the crate sends the same seven methods and models the same four notifications. `packages/sdk/client/src/client.ts` changed its module comment only, `packages/sdk/server/src/server.ts` changed internal typing only (the `@deepseek-ai/dsh-llm/types` module-augmentation target and `Pick<Fiber, 'dispose'>` fields), `python/sdk/src` is unchanged, and `apps/cli/src` changed without touching the launcher grammar (launch spec re-baseline). No crate obligation changes.

The crate MUST keep unknown-tolerant parsing: an unrecognized content-block `type` (or a known tag with a malformed body) MUST fall through to `ContentBlock::Unknown(Value)` rather than fail the parse (`src/protocol.rs:63-73`; the reference clients are untyped here).

---

### 2. Request methods (C→S)

| Method | Params | Result | Upstream evidence |
|---|---|---|---|
| `initialize` | `{cwd, provider, model, approvalRequests?, reasoningEffort?, maxTokens?, capabilities?}` — only `cwd`, `provider`, `model` are required | `{serverInfo: {name, version}}` | at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:18-33,211`; dispatch/handler `packages/sdk/server/src/server.ts:223-263,500-501` |
| `session/prompt` | `{sessionId, contentBlocks}` | `{messageId}` | at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:71-96,212`; dispatch/handler `packages/sdk/server/src/server.ts:270-289,502-503` |
| `session/query` | `{sessionId, contentBlocks}` — the first text block may select a native `/` command | `{kind: "prompt", messageId}` or `{kind: "command", execution}` | **Declared upstream, NOT sent by this crate.** at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:99-113,213`; dispatch/handler `packages/sdk/server/src/server.ts:297-340,504-512`; divergences §7.7, non-goal §8 |
| `session/resume` | `{sessionId}` | `{}` — `Record<string, never>`; never parsed | at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:119-122,214`; dispatch `packages/sdk/server/src/server.ts:513-519`; wrappers — Python `resume_session` (`python/sdk/src/deepseek_harness/api.py:179-186`, `client.py:220-226`), TS `resumeSession` (`packages/sdk/client/src/api.ts:115`, `client.ts:368-370`) |
| `session/wait` | `{sessionId}` — must name an SDK-owned session; an unknown id is rejected, never created | `{}` — never parsed | at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:125-128,215`; dispatch `packages/sdk/server/src/server.ts:520-524`; **deliberately wrapped here** (§7.8; [ADR: session observation and wait](../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md)) as `HarnessClient::wait_for_session` / `Session::wait` (unbounded by `request_timeout`); no reference SDK wrapper |
| `session/working-directory/get` | `{sessionId}` | `{cwd}` | at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:131-134,216`; dispatch `packages/sdk/server/src/server.ts:525-532`; wrappers — Python `get_working_directory` (`python/sdk/src/deepseek_harness/api.py:204-207`, `client.py:243-250`), TS `getWorkingDirectory` (`packages/sdk/client/src/api.ts:236`, `client.ts:377-379`) |
| `session/working-directory/set` | `{sessionId, path}` | `{cwd}` | at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:137-146,217`; dispatch `packages/sdk/server/src/server.ts:525-534`; wrappers — Python `set_working_directory` (`python/sdk/src/deepseek_harness/api.py:209-212`, `client.py:252-259`), TS `setWorkingDirectory` (`packages/sdk/client/src/api.ts:246`, `client.ts:387-389`) |
| `shutdown` | none (`params` omitted by both references) | `{}` | at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:218`; dispatch/handler `packages/sdk/server/src/server.ts:446-449,536-537` |

Normative rules:

1. The crate MUST send only these seven method strings (amended 2026-12-19 to add `session/wait` per [ADR: session observation and wait](../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md); the earlier rule bound six). Amended 2026-11-06 at `dsh-v0.2.2-rc.1`: upstream now declares eight methods, the addition being `session/query`; it MUST NOT be sent by this crate (§7.7, §8), so the sent set stays exactly these seven. The method strings are wire constants, not an extension point. `session/wait` MUST NOT be bounded by `request_timeout`, matching `Session::run`'s unbounded receipt and idle waits; callers apply deadlines locally with `tokio::time::timeout`.
2. `initialize` MUST be the first request on the transport, and `start()` MUST await its result before returning. `session/prompt` before a successful `initialize` is rejected by the runtime (`packages/sdk/server/src/server.ts:271` — `SDK server is not initialized`).
3. `session/prompt.contentBlocks` MUST be sent verbatim as the user message (`packages/sdk/protocol/src/types.ts:74-75`); the runtime does not re-normalize non-image blocks (`packages/sdk/server/src/server.ts:59-73`).
4. `shutdown` MUST be sent only by the close ladder. The runtime disposes server-owned agents and subscriptions to quiescence and returns `{}` (`packages/sdk/server/src/server.ts:440-449`); the plugin then exits 0.
5. Outgoing request ids SHOULD stay string UUIDs; incoming ids MUST accept both string and number, matching the reference transports.
6. `serverInfo.name` MUST equal `deepseek-harness-sdk-runtime` exactly; `serverInfo.version` is a fixed runtime literal with **no version negotiation** (`packages/sdk/server/src/server.ts:262`). Strict name equality is a deliberate, documented divergence (§7.4).
7. **Documented runtime behavior — resumed-session model route (recorded 2026-11-06 at `dsh-v0.2.2-rc.1`), not a crate obligation.** `session/resume` applies the initialized route to the restored session: the initialized `provider`/`model` replaces the restored session's stored model selection, and a stored `reasoningEffort` survives only when the previous provider and model both equal the initialized ones (`packages/sdk/server/src/server.ts:574-590`; replacement comment `:577`, effort fallback `:581-585`). The crate sends no model fields on resume, so nothing in its request changes; a consumer MUST NOT assume the stored route is kept.

---

### 3. Notifications (S→C)

| Notification | Payload | Emission site |
|---|---|---|
| `session.event` | `{sessionId, event}` — the full session-log event envelope | `packages/sdk/server/src/server.ts:171-179` |
| `session.status` | `{sessionId, status: "idle" \| "running"}` | `packages/sdk/server/src/server.ts:185-187` |
| `subagent.started` | `{parentSessionId, childSessionId}` — emitted only when `session.header.origin === 'subagent'` and a parent exists | `packages/sdk/server/src/server.ts:188-196` |
| `subagent.finished` | `{provider, agentId, parentSessionId, childSessionId, status: "ok" \| "error", stopReason, lastAssistantMessage?}` | `packages/sdk/server/src/server.ts:197-215` |
| `user-question.cancelled` | `{requestId, sessionId}` — added upstream 2026-11-06; **not modelled by this crate** | `packages/sdk/server/src/user-questions.ts:41` |
| `session.query.completed` | `{sessionId, commandId, finalResponse, finishReason}` — added upstream 2026-11-06; **not consumed by this crate** (§7.7) | `packages/sdk/server/src/query-activity.ts:154` |

The first four rows are the crate's whole model. The last two are upstream declarations recorded so the "must not invent others" rule reads as intentional; both reach the crate only as unknown notification methods on the opaque subscription path.

Type evidence at `dsh-v0.2.2-rc.1`: `packages/sdk/protocol/src/types.ts:148-191` (the four payload interfaces), `:193-207` (the notification map, six members), `:52-57` (`SdkUserQuestionCancelled`); `session.status` vocabulary `packages/core/agent/src/runtime-types.ts:129-136`; `SubagentStopReason` five reasons `packages/subagent/subagent/src/types.ts:233-244`; `subagent.finished.status` is a deployment mapping (`packages/sdk/server/src/server.ts:86,208`), so `max-tokens` can map to `ok`.

Normative rules:

1. The crate MUST model exactly its four names (`session.event`, `session.status`, `subagent.started`, `subagent.finished`) and MUST NOT invent others. Amended 2026-11-06 at `dsh-v0.2.2-rc.1`: upstream declares **six** names, adding `user-question.cancelled` and `session.query.completed` (both recorded in the table above); the crate models neither, and both arrive only through its unknown-method path.
2. `session.event.event` MUST stay an untyped `Value` in the crate: the event vocabulary is merge-extensible, and session format v2 changed it (§5.2). Parsing it into a closed Rust enum would break on the next upstream addition.
3. `session.status` and `subagent.finished.status` / `stopReason` SHOULD stay strings rather than closed enums, matching both reference clients' unknown-value strategy. Their runtime vocabularies are documented here, not enforced at parse time.
4. `subagent.started` MUST be treated as the only source of client-side parent→child edges; the tree filter is derived from it (§4.3). Amended 2026-11-06: the runtime emits it only for a session whose `session.header.origin === 'subagent'` with a known parent (`packages/sdk/server/src/server.ts:188-196` — the gate at `:190` precedes the notification at `:195`); an ordinary fork creates a child session but emits **no** edge, so the crate's tree is exactly what the runtime reports, never an inferred fork lineage.

Re-verification record (2026-10-17): §3 was re-verified at `dsh-v0.2.1-rc.1` (Task 1 report W-3) — the four notifications, their payload shapes, and their emission sites hold with moved line numbers only (`packages/sdk/server/src/server.ts:103-147` at the tag). No §3 rule changed; nothing is restated here.

Re-verification record (2026-11-06, `dsh-v0.2.2-rc.1`): §3 re-ran green with two additions and one narrowing — the four pre-existing payloads are unchanged (`packages/sdk/protocol/src/types.ts:148-191`), the map grew to six names (`:193-207`), and `subagent.started` is now gated on the session origin (`packages/sdk/server/src/server.ts:188-196`). The crate's model and rules are unchanged; §4.4's tree filter is unaffected because the runtime's edge set only became more specific.

---

### 4. Session-tree semantics

1. `Session::run` MUST subscribe to the session tree **before** writing the `session/prompt` request, so the receipt notification and everything after it are observed from the first broadcast. Python and TypeScript both subscribe before prompting (`python/sdk/src/deepseek_harness/client.py:268-299`; `packages/sdk/client/src/api.ts:186,191-196`).
2. The receipt MUST be matched on `agent/inbox/spliced` → `inserted[].id` equal to the returned `messageId`. Matching `.messageId` never fires and would hang every run. Producer evidence: `packages/core/agent/src/types.ts:87-94`; both clients match `.id` (`python/sdk/src/deepseek_harness/api.py:192-202`; `packages/sdk/client/src/api.ts:289-293`).
3. The activity interval MUST end at the **root** session's idle; descendant idle notifications MUST NOT terminate it.
4. The tree filter MUST accept a `subagent.*` edge when the parent is already in the tree or the child is the root, and MUST key every other notification on `sessionId` (both references implement this identically — `python/sdk/src/deepseek_harness/client.py:492-536`; `packages/sdk/client/src/client.ts:370-381,417-439`).
5. Malformed peer lines MUST be skipped, not rejected: blank lines, non-JSON, and invalid UTF-8 are dropped and reading continues (`python/sdk/src/deepseek_harness/client.py:352-364`; `packages/sdk/protocol/src/transport.ts:180-189,201-208`). A local framing guard (16 MiB line) MAY reject.
6. stderr MUST be captured as a bounded tail and embedded in close/transport diagnostics together with the exit status (`python/sdk/src/deepseek_harness/client.py:60,370-375,433-456`; `packages/sdk/client/src/client.ts:29,445-451,460-466`). The crate's tail is 400 lines; its *embedded* text is additionally capped (a documented local divergence, §7.3).

---

### 5. Content-block vocabulary

### 5.1 The six variants (normative)

`ContentBlockMap` has **six** members — `text`, `reasoning`, `image`, `file`, `tool-call`, `tool-result` (`packages/llm/llm/src/types.ts:112-118`, frozen basis `c389f96bf3`). The crate MUST model all six as typed variants — a crate rule that stays normative even though the upstream map has since drifted (§5.1.1):

| Variant | Shape | Upstream evidence |
|---|---|---|
| `text` | `{type:"text", text}` | `packages/llm/llm/src/types.ts:55-58` |
| `reasoning` | `{type:"reasoning", text}` | `packages/llm/llm/src/types.ts:61-64` |
| `image` | `{type:"image", attachment: ImageAttachmentRef}` | `packages/llm/llm/src/types.ts:72-76` |
| `file` | `{type:"file", attachment: FileAttachmentRef}` | `packages/llm/llm/src/types.ts:84-87` |
| `tool-call` | `{type:"tool-call", id, name, arguments}` — `arguments` is a **raw JSON string** | `packages/llm/llm/src/types.ts:92-98` |
| `tool-result` | `{type:"tool-result", toolCallId, content: ContentBlock[], isError?}` — `content` is recursive | `packages/llm/llm/src/types.ts:102-107` |

`FileAttachmentRef` MUST be `{attachmentId, name, bytes}` (`packages/attachment/attachment/src/types.ts:39-46`).

`ImageAttachmentRef` MUST be `{attachmentId, mediaType, bytes, width, height, name?, originalDimensions?}` where `originalDimensions?: {width, height}` (`packages/attachment/attachment/src/types.ts:11-34`). `originalDimensions` is present only when normalization reduced the image (`packages/attachment/attachment/src/types.ts:24-31`); the crate MUST model it so that parse → serialize round-trips without loss (Track B F-4: re-serializing a parsed image block currently drops it).

#### 5.1.1 Drift amendment (2026-09-24): `ContentBlockMap` at `dsh-v0.1.7-rc.1`

Re-verification at tag `dsh-v0.1.7-rc.1` (commit `46a7f68b0922371ce7144b668b90e377d8e799f4`, 2026-09-23) found exactly one drifted cluster: the LLM-level `ContentBlockMap`. Upstream facts at that tag (all citations `path:line` at the tag):

- `ContentBlockMap` (`packages/llm/llm/src/types.ts:138-146`) has **seven** members: `text`, `reasoning`, `image`, `file`, `tool-call`, `tool-addition` (`types.ts:115-124`), `tool-removal` (`types.ts:127-130`). `tool-result` is no longer a member, and `ToolResultBlock` is deleted (no occurrence under `packages/llm`). The two new developer tool-change blocks are "reserved for Session V4 persistence; providers and UI reject them until their producers and consumers are implemented together" (map doc comment, `types.ts:132-137`).
- Tool results moved from a content-block `type` to a **message role**: `createToolResultMessage` produces `role: 'tool'` messages carrying `toolCallId`, `content: readonly ContentBlock[]`, and message-level `isError` (`packages/llm/llm/src/message.ts:287-305`). The old `{type, toolCallId, content, isError}` block shape still appears in SDK-client wire fixtures (`packages/sdk/client/tests/sdk-client.spec.ts:141`) and as a retired nested-block rejection case in provider serialization tests (`packages/llm/llm-deepseek/tests/serialize.spec.ts:453`).
- `ImageBlock` gained an optional `offloaded?: true` (`packages/llm/llm/src/types.ts:88`) — a merge-extensible addition.

**Crate divergence (normative).** The crate's surface is unchanged and remains normative as it stands: `ContentBlock` (`src/protocol.rs:35-78`) keeps its **six typed variants plus the `Unknown` passthrough**. Unknown upstream kinds — `tool-addition`, `tool-removal`, and any future map member — MUST degrade to `ContentBlock::Unknown(Value)` verbatim, per §1's unknown-tolerant rule and §5.2's escape hatch. `ContentBlock::ToolResult` stays a typed variant (the block shape survives in wire fixtures, and message-level tool-result `content` is still `ContentBlock[]`). `ImageBlock.offloaded` is not modeled (unknown fields on a known block are ignored per §5.2). This is peer-parity with the Python baseline, which is untyped at this level. A contributor MUST NOT "fix" the crate toward the upstream map — adding `tool-addition` / `tool-removal` variants, removing `ToolResult`, or modeling `offloaded` — without a superseding spec decision (PM decision 2026-09-24, plan `11-dsh-0.1.7-rc1-realignment`).

### 5.2 `file` is an addition, not a replacement

`ContentBlock::Unknown` MUST remain the fallback for unrecognized tags and malformed bodies. Adding `File` narrows what falls through; it MUST NOT remove the escape hatch, and the crate MUST NOT `deny_unknown_fields` anywhere on the wire path.

The rustdoc "known variants" count MUST say six, not five.

### 5.3 Session format v2 (event vocabulary, not a wire change)

`SESSION_FORMAT_VERSION` is **2** (`packages/core/session/src/types.ts:86`). v2 changed the `session.event` vocabulary:

- `assistant/message` now carries an embedded `stream: AssistantStreamRecord[]` (`packages/core/session/src/types.ts:305-313`).
- `assistant/attempt` was added (`packages/core/session/src/types.ts:319`).
- `assistant/chunk` was removed.

Because the crate keeps `session.event.event` untyped (§3.2), the run path is unaffected: `final_response` keeps the reversed-scan derivation of §6.2, and `finish_reason` reads the last root `turn/end`'s `data.reason.kind`. The crate MUST NOT claim `assistant/chunk` support and MUST NOT parse the embedded v2 stream (non-goal). Documentation MUST state the v2 vocabulary.

#### 5.3.1 Supersession amendment (2026-09-24): `SESSION_FORMAT_VERSION` at `dsh-v0.1.7-rc.1`

The frozen statement above records the frozen basis and is correct there: `SESSION_FORMAT_VERSION = 2` at `c389f96bf3` (`packages/core/session/src/types.ts:86`, re-observed 2026-09-24). The fact is superseded within the studied range `dsh-v0.1.5-rc.2 → dsh-v0.1.7-rc.1`: the constant is **3** at `dsh-v0.1.5-rc.2` (`types.ts:88` at that tag) and **4** at `dsh-v0.1.7-rc.1` (`types.ts:89` at the baseline tag) — a one-way upgrade: the version is "a single monotonic integer", historical generations are translated forward on read, and there is no version negotiation (constant doc comment `packages/core/session/src/types.ts:68-89`; header translation `:93`; both at the baseline tag). No crate rule in §5.3 changes: `session.event.event` stays opaque (§3.2), so the advance to V4 alters no wire or parsing obligation and the run path is unaffected exactly as stated above; the MUST NOT rules (no `assistant/chunk` claim, no embedded-stream parsing) apply to every generation. Evidence: plan `11-dsh-0.1.7-rc1-realignment` Task 1 report plus pinned-ref re-observation of both anchors on 2026-09-24 (`git show <tag>:packages/core/session/src/types.ts` → `SESSION_FORMAT_VERSION` 3 at `dsh-v0.1.5-rc.2`, 4 at `dsh-v0.1.7-rc.1`); §5.1.1 records the matching "reserved for Session V4 persistence" note. (Amendment 2026-09-24, plan `11-dsh-0.1.7-rc1-realignment`, QC finding F-002.)

Re-verification record (2026-10-17): §5 was re-verified at `dsh-v0.2.1-rc.1` (Task 1 report W-10–W-14, W-21–W-25). Every §5 rule holds with moved line numbers only (`SESSION_FORMAT_VERSION = 4` at `packages/core/session/src/types.ts:90`; `ContentBlockMap` keeps its seven §5.1.1 members at `packages/llm/llm/src/types.ts:137-144`). No §5 content is restated or changed.

---

### 6. Field-level parity table (Python baseline)

### 6.1 `Config`

Python `DeepSeekHarnessConfig` (`python/sdk/src/deepseek_harness/api.py:14-37`) is the baseline; the TypeScript mirror is `packages/sdk/client/src/types.ts:23-53` plus `packages/sdk/client/src/types.ts:54-79` for the high-level wrapper. The authoritative field-by-field contract (types, defaults, rationale) is `dsh-runtime-launch-contract.md` §6.1; this section records only the **parity verdicts**.

| Python field | Crate field | Verdict |
|---|---|---|
| `provider`, `model`, `max_tokens` | same names | parity |
| `reasoning_effort` | `reasoning_effort: Option<String>` | parity — omit-when-unset rule §6.3 |
| `cwd`, `runtime_cwd` | same names | parity |
| `dsh_bin`, `profile`, `patches`, `dsh_home` | same names | parity (launch half in the launch spec) |
| `env` | `env` | parity; caller entries win on collision |
| `initialize_timeout_seconds` | `initialize_timeout: Option<Duration>` | parity on default (30 s); Rust models `None` as unbounded (§6.4) |
| `request_timeout_seconds` | `request_timeout` | parity (`None` = unbounded) |
| `shutdown_timeout_seconds` | `timeouts` (close-ladder struct) | parity in behaviour; Rust splits the ladder into typed tiers |
| `base_url`, `api_key` | same names | parity (injected as `DEEPSEEK_BASE_URL` / `DEEPSEEK_API_KEY`) |

Crate-only fields MUST NOT exist beyond `timeouts` (the close-ladder struct, a local composition of Python's single `shutdown_timeout_seconds`). Python-only fields MUST NOT be dropped silently: `next_request` / `respond` / `notify` are a **Python-only** low-level surface and stay a non-goal (the runtime sends client-directed requests only to a client that opts in at `initialize` — §7.2, §8 — and this crate never opts in, auto-answering them `-32601`).

**Additive upstream options (recorded 2026-11-06 at `dsh-v0.2.2-rc.1`).** Python `DeepSeekHarnessConfig` gained `on_user_question: UserQuestionHandler | None = None` (`python/sdk/src/deepseek_harness/api.py:40`) and `approval_requests: bool = False` (`:41`); TypeScript's `HarnessClientOptions` mirror gained `onUserQuestion?` (`packages/sdk/client/src/types.ts:26`), and `DeepSeekHarnessOptions` gained `reasoningEffort?` / `maxTokens?` / `approvalRequests?` (`:66,68,70`). All are optional and additive, but they split two ways. `on_user_question` / `onUserQuestion` and `approval_requests` / `approvalRequests` gate the §8 opt-in surfaces this crate deliberately does not wrap. `reasoningEffort` and `maxTokens` are **already supported** through the crate's own `initialize` fields — `Config::reasoning_effort` (omit-when-unset, §6.3) and `Config::max_tokens` (the `max_tokens` parity row above). No crate obligation follows either way: the crate's `Config` field set stays exactly the list above, and the "no silent drop" rule still binds only the low-level Python-only methods.

### 6.2 `RunResult`

| Field | Python | TypeScript | Crate |
|---|---|---|---|
| `session_id` | yes | yes | yes |
| `final_response` | yes | yes | yes |
| `finish_reason` | yes | yes (`finishReason: string \| null`, added 2026-11-06) | yes — follows Python |
| `events` | yes | yes | yes |
| `notifications` | yes | yes | yes |
| `session_root` | **no** (removed) | no | **MUST NOT** exist |

Evidence at `dsh-v0.2.2-rc.1`: `python/sdk/src/deepseek_harness/api.py:44-53`; `packages/sdk/client/src/types.ts:74-85`; upstream asserts the removal at `python/sdk/tests/test_client.py:968,990,994`.

Derivation algorithms MUST match Python exactly except where §7 records a divergence:

- `final_response` — reversed scan for the last root `assistant/message` whose `data` is an object and whose resolved `content` (`data.message.content` when `data.message` is an object, else `data.content`) is an array; a malformed last `assistant/message` (non-object `data` or non-array `content`) is skipped via `continue` and the scan falls back to the next earlier `assistant/message` (Python `continue` inside `reversed()`, `python/sdk/src/deepseek_harness/api.py:298-315`); a string `text` contributes its value while `null`, a missing `text`, or any other non-string `text` contributes `""` (Python coerces a *truthy* non-string `text` through `str()` instead — a recorded divergence, §7.6); `""` when no usable `assistant/message` exists.
- `finish_reason` — last root `turn/end`'s `data.reason.kind` inside the activity interval; no `turn/end` → `None`; a malformed last `turn/end` → protocol error with the exact message `turn/end event requires a string data.reason.kind`; malformedness is checked only on the last one (reversed scan) (`python/sdk/src/deepseek_harness/api.py:318-334`).
- The runtime's `turn/end` reason vocabulary is **seven** kinds — `completed`, `aborted`, `blocked`, `error`, `max-tokens`, `interrupted`, `forked` (`packages/core/session/src/types.ts:206-235`, `forked` at `:234`; corrected 2026-11-06, F-1 below) — and MUST stay a string, not a closed enum.

**Fact corrections (recorded 2026-11-06 at `dsh-v0.2.2-rc.1`).** Three statements in this section were written from a smaller upstream surface. All three are corrections of documented facts, not of crate rules:

- **F-1 — the `turn/end` vocabulary is seven kinds, not six.** `forked` (`packages/core/session/src/types.ts:234`) already existed at the `dsh-v0.2.1-rc.1` baseline (`types.ts:229` at that tag; introduced by `8696ec6cef`, 2026-09-17), so the 2026-10-17 re-verification missed it rather than upstream adding it in `dsh-v0.2.2-rc.1`. The crate's rule is exactly why the extra kind is harmless: `finish_reason` returns the raw string and never enumerates kinds.
- **F-2 — Python's `Session.run()` now routes through `session/query`.** `Session.run` calls the private `HarnessClient._query` (`python/sdk/src/deepseek_harness/api.py:237`), which posts `session/query` (`python/sdk/src/deepseek_harness/client.py:228-241`); `session_prompt` survives only as the low-level client method (`client.py:201-218`). `RunResult` itself is unchanged (five fields, `api.py:44-53`). This crate keeps `session/prompt` — a recorded divergence, §7.7.
- **F-3 — TypeScript's `RunResult` now carries `finishReason`.** `finishReason: string | null` (`packages/sdk/client/src/types.ts:74-85`, field at `:80`), with `finalResponse` documented as "final assistant text (empty when absent), native state-only result text, or a failure diagnostic" (`:77-78`). The crate keeps the five Python fields and still derives `finish_reason` itself because Python remains the alignment baseline (§6.2's crate column).

### 6.3 `reasoningEffort` — omit-when-unset (normative)

1. `Config::reasoning_effort: Option<String>`; `InitializeParams.reasoning_effort: Option<String>` serialized as the wire key `reasoningEffort`.
2. When unset (`None`) the key MUST be **omitted** from `params` entirely. When set, it MUST be sent as a non-empty string.
3. An empty or whitespace-only value MUST be treated as unset and dropped, never sent: the server rejects a non-string or empty `reasoningEffort` with `TypeError('initialize reasoningEffort must be a non-empty string')` (`packages/sdk/server/src/server.ts:227-229` at `dsh-v0.2.2-rc.1`). Python applies the same rule by only adding the key when the value is not `None` (`python/sdk/src/deepseek_harness/client.py:174-175`).
4. A set value is validated and applied by the server (`packages/sdk/server/src/server.ts:238-252`) and forwarded to every SDK-created agent (`packages/sdk/server/src/server.ts:568-573`).

### 6.4 `initialize` bound (normative)

1. `Config::initialize_timeout` defaults to **30 s** (`python/sdk/src/deepseek_harness/api.py:35` at `dsh-v0.2.2-rc.1`).
2. The bound MUST apply to the `initialize` handshake request only, not to the activity interval or to `session/prompt`.
3. `None` MUST mean **unbounded** and MUST remain expressible, so a caller can opt out deliberately. It is an explicit opt-out, not a legacy default and not a compatibility shim.
4. On expiry the crate MUST return its timeout error and MUST NOT leave the child running (`python/sdk/src/deepseek_harness/client.py:180-199` at `dsh-v0.2.2-rc.1` closes the client and appends the selected profile before raising).

TypeScript's default is 10 000 ms (`packages/sdk/client/src/launch.ts:12,151`; `packages/sdk/client/src/types.ts:44`). The crate follows **Python's 30 s**, consistent with the alignment baseline.

### 6.5 Notification callback contract (normative)

`Session::run` MUST accept a per-notification observer. The locked Rust shape is:

```rust
pub async fn run(
    &self,
    input: Input,
    on_notification: Option<&(dyn Fn(&Notification) + Send + Sync)>,
) -> Result<RunResult, Error>
```

Rules:

1. The callback MUST observe **every notification delivered to the run's session-tree subscription, in wire order** — including `session.event`, `session.status`, and `subagent.*`. This matches the TypeScript observer's documented scope: "every notification for this session tree, in wire order" (`packages/sdk/client/src/api.ts:152-156,186-200`).
2. The callback MUST be invoked **as notifications arrive**, not only at the end of the run. It MUST NOT be deferred until idle.
3. The callback MUST NOT change the returned `RunResult`: with and without a callback, `events` and `notifications` MUST contain the same sets in the same order. The callback observes; it does not filter or consume.
4. The callback MUST be a layer over the existing notification path, not a second subscription: the run already owns one tree subscription, and duplicating collection would double-count or race.
5. The callback MUST NOT be able to break the run's invariants. A `panic` in the callback is a caller bug and MAY propagate; the crate MUST NOT swallow it. (Neither reference client guards against a throwing callback.)
6. `Session::run` MUST keep taking `&self`; the callback MUST NOT require the caller to give up ownership of the session. A caller needing shared mutable state uses interior mutability (`Arc<Mutex<..>>`) captured by the closure — that is why the bound is `Send + Sync` rather than `FnMut`.
7. The callback is **optional and additive**: passing `None` MUST behave exactly like today's run path.

Python's analogue is `on_notification: Callable[[Notification], None] | None` (`python/sdk/src/deepseek_harness/api.py:124-131,139-144`), delivered by draining a subscription while waiting (`python/sdk/src/deepseek_harness/client.py:268-315`). TypeScript's is `onNotification?: (notification) => void` (`packages/sdk/client/src/api.ts:150-156`), invoked inline in the collect path (`packages/sdk/client/src/api.ts:186-200`). The crate follows the **behaviour** both share (arrival-order observation of the tree) and the **shape** of neither verbatim, because Rust cannot take an optional owning closure without changing the receiver; the signature above is the architect's locked decision and is normative.

Re-verification record (2026-10-17): §6 was re-verified at `dsh-v0.2.1-rc.1` (Task 1 report W-5–W-8, W-18–W-19). Every parity verdict and derivation rule holds with moved line numbers only (Python `final_response` / `finish_reason` now at `python/sdk/src/deepseek_harness/api.py:230,250`). No §6 content is restated or changed.

Re-verification record (2026-11-06, `dsh-v0.2.2-rc.1`): §6 re-ran with four changed facts and no changed rule — F-1 (seven `turn/end` kinds), F-2 (Python `run()` → `session/query`), F-3 (TypeScript `finishReason`), and F-4 (additive optional config fields, §6.1). The derivation algorithms are unchanged at `python/sdk/src/deepseek_harness/api.py:298-315` (`final_response`) and `:318-334` (`finish_reason`), and the baseline `RunResult` still holds five fields at `:44-53`; the crate's field set and verdicts above are unchanged.

---

### 7. Documented divergences

Each divergence below is deliberate and MUST be stated in rustdoc and, where user-visible, in the README pair. A contributor MUST NOT "fix" one back to reference behaviour without a superseding spec decision.

### 7.1 `DSH_HOME` fallback

The crate resolves `~/.dsh` when no home is configured, where Python raises `ValueError`. Rationale and citations: `dsh-runtime-launch-contract.md` §3.3.

### 7.2 No client-directed request API

Python exposes `next_request` / `respond` / `respond_error` / `notify` (`python/sdk/src/deepseek_harness/client.py:214-260`); TypeScript exposes none (`packages/sdk/client/src/client.ts:265-268`). The crate follows TypeScript: client-directed requests are auto-answered `-32601` and are not public API (`src/client/read_loop.rs:134-149`). The runtime emits client-directed requests only to a client that opts in at `initialize` — `approval/request` needs `approvalRequests: true` and `user-question/ask` needs `capabilities.userQuestions: true` (`packages/sdk/server/src/server.ts:130-144,246-259`; §8). This crate sends neither opt-in and auto-answers `-32601`, so this costs nothing. Non-goal, not a gap.

### 7.3 Malformed-notification policy is stricter than both references

The crate fails the run with a protocol error when a `session.event` or `session.status` payload fails its shape check, in receipt-wait, event-collection, and idle-detection paths (`src/api.rs:220-240,261-280,285-303`). Python silently skips a malformed `event` / `status` and only raises on a malformed last `turn/end` (`python/sdk/src/deepseek_harness/api.py:149-181,245-246`); TypeScript raises for a malformed `session.event` envelope but ignores a malformed `session.status` (`packages/sdk/client/src/api.ts:189,210-212,264-286`).

Verdict: **keep the strictness** (it converts a silent hang into a typed failure) but **do not claim it is Python parity**. The rustdoc MUST say the policy is intentionally stricter. This is one place where "follows Python" does not hold, and the docs must say so.

Related: the crate's embedded stderr text is capped (8 KiB, newest lines first) while both references embed the whole 400-line tail; and the crate's broadcast buffer is bounded with a fail-fast on observed lag where Python's queue is unbounded. Both are documented local robustness choices, not parity claims.

### 7.4 Strict `serverInfo.name` equality

The crate requires exact equality with `deepseek-harness-sdk-runtime` (`packages/sdk/server/src/server.ts:168`); Python treats the fields as optional and TypeScript checks presence only. Deliberate: an upstream rename should fail loudly rather than be silently accepted.

### 7.5 Rust-only ergonomics

No `DeepSeekHarness::run` convenience and no lazy start: the crate requires an explicit `DeepSeekHarness::start`. Python has both a `run` convenience and lazy start (`python/sdk/src/deepseek_harness/api.py:121,124-131`); TypeScript lazily starts inside `run` (`packages/sdk/client/src/api.ts:177`). The divergence is documented in the crate's README and stays a non-goal.

### 7.6 Non-string `text` in `final_response`

Python appends `str(block.get("text") or "")` (`python/sdk/src/deepseek_harness/api.py:226`), which **coerces** a *truthy* non-string `text`: `42` → `"42"`, `true` → `"True"`, `[1]` → `"[1]"`, `{"a": 1}` → `"{'a': 1}"`. The crate contributes `""` for **every** non-string `text` — `null`, a missing key, and any truthy non-string alike. The two therefore agree wherever `text` is a string, `null`, or absent (and on every falsy non-string, which Python also maps to `""`), and diverge only on a truthy non-string value, which a conformant runtime never emits: `text` blocks are strings (`packages/llm/llm/src/types.ts:55-58`).

Verdict: **keep the crate's rule**. Faithfully emulating `str()` for arbitrary JSON values would need a Python-`repr` formatter (bool → `True`, float `1.0` → `"1.0"`, dict → `{'a': 1}`, `inf`, …) to serve a path unreachable from a conformant runtime, which the crate's simplicity rules reject. The rustdoc on `RunResult::final_response` and `derive_final_response` states the real rule and points here; the `derive_final_response` unit table asserts both the shared-domain parity and these divergence rows.

### 7.7 `Session::run` stays on `session/prompt`

`Session::run` MUST keep posting `session/prompt` (§2), so a leading `/` in run input is ordinary **prompt text**, never a native command. Both reference SDKs' *public* `run()` now route through the new `session/query` instead — Python calls the private `HarnessClient._query` (`python/sdk/src/deepseek_harness/api.py:215-237`, `client.py:228-241`), TypeScript reaches it through the internal `queryInput` helper (`packages/sdk/client/src/api.ts:260-265`, `client.ts:590-598`). The crate performs no command routing and does not need to: `prompt()` enqueues verbatim and contains no `/` branch (`packages/sdk/server/src/server.ts:270-289`); the branch exists only in `query()` (`:297-340`, at `:301`).

The crate also MUST NOT consume `session.query.completed` (§3): it is an unknown notification name to this crate, delivered through the opaque subscription path, and run completion is still the root session's idle (§4.3). Consequence a consumer must know: on this crate `/plan`, `/review`, and any other native command are sent to the model as prompt text rather than executed by the runtime. Recorded 2026-11-06 at `dsh-v0.2.2-rc.1` from T1 facts F-2 and W-9 (Task 1 report §5, §6); the alternative is a new feature, not a parity fix, and is deferred in §8.

### 7.8 `session/wait` wrapper (unbounded by `request_timeout`)

The crate wraps upstream's `session/wait` (`{sessionId}` → `{}`) as `HarnessClient::wait_for_session` and `Session::wait` (§1, §2; governed by [ADR: session observation and wait](../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md)), bringing the outbound method set to seven. Neither the Python nor the TypeScript reference SDK exposes `session/wait` on its public surface — upstream consumes it internally through raw `request()` — so wrapping it here is a deliberate, documented divergence, not Python parity.

`session/wait` MUST NOT be bounded by `Config::request_timeout` / `ClientTimeouts::request_timeout`: it waits for the target SDK-owned session tree to become idle, matching `Session::run`'s unbounded receipt and idle waits. Callers needing a local deadline wrap the call in `tokio::time::timeout`, which abandons only the local wait and does not cancel runtime work. Calling `session/wait` with an id not owned by the runtime fails with `Error::JsonRpc` and never creates a session.

---

### 8. Deferred and non-goal surface

These are **out of scope** and MUST NOT be documented as delivered:

- Inline encoded-image prompt blocks (`SdkEncodedImageBlock`, `packages/sdk/protocol/src/types.ts:78-90` at `dsh-v0.2.2-rc.1`): needs a prompt-side type distinct from `ContentBlock::Image`; own plan.
- Python-only `next_request` / `respond` / `notify` (§7.2).
- A Rust `expandAssistantStream` equivalent for v2 embedded streams (§5.3).
- TypeScript-parity helpers (the crate has no TS parity contract).
- Protocol version negotiation (`serverInfo.version` is a fixed runtime literal).
- `session/wait` was formerly listed here (recorded 2026-10-17 at `dsh-v0.2.1-rc.1`). It is **no longer a non-goal**: amended 2026-12-19 per [ADR: session observation and wait](../../adr/implemented/architecture/2026-12-21-session-observation-and-wait.md), the crate wraps it for passive session control (`Session::wait` / `HarnessClient::wait_for_session`). The reference SDKs still do not wrap it, so this is a deliberate feature divergence recorded in §1, §2, and §7.8; it sends no input, requires an existing SDK-owned session, and is unbounded by `request_timeout`.
- `session/query` (recorded 2026-11-06 at `dsh-v0.2.2-rc.1`) — **decided non-goal, not a gap.** Upstream declares it (`packages/sdk/protocol/src/types.ts:99-113,213`; dispatch `packages/sdk/server/src/server.ts:504-512`), but no *public* reference surface exposes it: Python's only wrapper is the private `HarnessClient._query` (`python/sdk/src/deepseek_harness/client.py:228`), and TypeScript's `HarnessSession` offers only `getWorkingDirectory` / `setWorkingDirectory` / `run` (`packages/sdk/client/src/api.ts:236,246,260`), reaching `session/query` solely through the internal `queryInput` helper (`packages/sdk/client/src/client.ts:590-598`). No crate consumer has asked for slash-command routing, and `Session::run` deliberately keeps `session/prompt` (§7.7). Wrapping it would add a feature, not restore parity.
- `approval/request` (recorded 2026-11-06 at `dsh-v0.2.2-rc.1`) — **decided non-goal, not a gap.** It is a server→client request the server only sends after the client opts in with `initialize.approvalRequests === true` (`packages/sdk/protocol/src/types.ts:239-242`, field `:22`; gate `packages/sdk/server/src/server.ts:130-144,258`). The crate never sends the field and auto-answers client-directed requests `-32601` (§7.2), so it cannot receive one; no public reference wrapper exists either.
- `user-question/ask` (recorded 2026-11-06 at `dsh-v0.2.2-rc.1`) — **decided non-goal, not a gap.** Same opt-in shape: `initialize.capabilities.userQuestions === true` (`packages/sdk/protocol/src/types.ts:59-62`, field `:32`; gate `packages/sdk/server/src/server.ts:259`), with the paired cancellation notification at `packages/sdk/server/src/user-questions.ts:41`. No public reference wrapper, and no crate consumer for host-answered questions.

---

## Invariants

- `initialize` is the first request on the transport, and `start()` awaits its result before returning (§1, §7).
- `serverInfo.name` equals `deepseek-harness-sdk-runtime` exactly; `serverInfo.version` is a fixed runtime literal with no version negotiation (§7.4).
- Outgoing request ids stay string UUIDs; incoming ids accept both string and number (§1).
- The crate sends the seven request methods in §2 and models the four notifications in §3; unknown methods stay opaque and unknown notifications remain passive.
- The Python SDK is the parity baseline; every divergence is recorded in §7 and nowhere implied.

## Where it lives

- Implementation: `src/protocol.rs`, `src/transport.rs`, `src/client/`, `src/api.rs`, `src/lib.rs`.
- Tests: `tests/run_semantics.rs`, `tests/common/fake_runtime.rs` (the scripted fake runtime).
- Sibling specs: [`../runtime/dsh-runtime-launch-contract.md`](../runtime/dsh-runtime-launch-contract.md), [`../runtime/dsh-runtime-process-lifecycle.md`](../runtime/dsh-runtime-process-lifecycle.md), [`../architecture/overview.md`](../architecture/overview.md).

## Change obligations

Any change to request methods, notifications, session-tree semantics, content-block vocabulary, field parity, or documented divergences MUST update this spec (and the parity tables) in the same change. Upstream drift is handled through the verification obligations and citation index below.

### 9. Verification obligations

A change to this contract MUST be verifiable by:

1. **Protocol unit tests** asserting: `reasoningEffort` is absent when `None` and present when `Some`; a blank value is dropped; a `{"type":"file",...}` block parses to the typed variant; an image block with `originalDimensions` round-trips parse → serialize; an unknown tag still reaches `Unknown`; `SessionResumeParams` / `SessionWorkingDirectoryParams` serialize as `{"sessionId"}`, `SessionWorkingDirectorySetParams` as `{"sessionId","path"}`, and `SessionWorkingDirectoryResult` parses `{"cwd"}` (added 2026-10-17 with the §2 rows).
2. **A callback test** driven by the fake runtime: the callback fires for every notification the client received, in arrival order, and the returned `RunResult` is byte-identical to the no-callback path.
3. **A bounded-handshake test**: a fake runtime that accepts the frame and never replies makes `start()` fail within the configured bound instead of hanging.
4. **A parity table check**: the crate's `Config` / `RunResult` field sets match §6.1 / §6.2, asserted by exhaustive destructuring so an added or removed field breaks the build. Extended 2026-10-17 to the new wrappers: the directive-scripted fake runtime asserts that `HarnessClient::{resume_session,get_working_directory,set_working_directory}` (and the `api.rs` wrappers over them) emit exactly the §2 method strings with the §2 params shapes.
5. **A removal grep** for `session_root` across spec, READMEs, and changelog fragment (AC5).

---

### 10. Citation index (upstream @ `c389f96bf3`)

| Path | Lines used |
|---|---|
| `packages/sdk/protocol/src/types.ts` | 16-33, 36-59, 43-53, 64-104, 106-119 |
| `packages/sdk/server/src/server.ts` | 39-41, 65-68, 95-127, 135-161, 168, 176-177, 206-237, 246-257, 285 |
| `packages/sdk/client/src/api.ts` | 150-156, 177, 186-200, 210-212, 264-293 |
| `packages/sdk/client/src/client.ts` | 29, 263-268, 370-381, 417-439, 445-455, 460-466 |
| `packages/sdk/client/src/launch.ts` | 12, 151 |
| `packages/sdk/client/src/types.ts` | 23-53, 69-79 |
| `packages/sdk/protocol/src/transport.ts` | 180-190, 201-208 |
| `packages/llm/llm/src/types.ts` | 55-58, 61-64, 72-76, 84-87, 92-98, 102-107, 112-118 |
| `packages/attachment/attachment/src/types.ts` | 11-34, 39-46 |
| `packages/core/session/src/types.ts` | 86, 198-222, 305-313, 319 |
| `packages/core/agent/src/types.ts` | 87-94 |
| `packages/core/agent/src/runtime-types.ts` | 103-110 |
| `packages/subagent/subagent/src/types.ts` | 252-263 |
| `python/sdk/src/deepseek_harness/api.py` | 14-37, 40-46, 121, 124-144, 149-181, 192-202, 211-228, 231-248 |
| `python/sdk/src/deepseek_harness/client.py` | 60, 147-148, 152-160, 214-260, 269-315, 352-364, 370-375, 433-456, 493-536 |
| `python/sdk/tests/test_client.py` | 880 |

Rust-side paths (`src/protocol.rs`, `src/api.rs`, `src/client/`) are cited at the v0.1 tree as the current state this contract amends.

Drift-amendment citations (upstream @ `dsh-v0.1.7-rc.1` = `46a7f68b0922371ce7144b668b90e377d8e799f4`, recorded 2026-09-24 — §5.1.1 and §5.3.1; every other row above stays frozen at `c389f96bf3`):

| Path | Lines used |
|---|---|
| `packages/llm/llm/src/types.ts` | 79-89, 115-124, 127-130, 132-137, 138-146 |
| `packages/llm/llm/src/message.ts` | 287-305 |
| `packages/core/session/src/types.ts` | 68-89, 93 |
| `packages/sdk/client/tests/sdk-client.spec.ts` | 141 |
| `packages/llm/llm-deepseek/tests/serialize.spec.ts` | 453 |

Re-baseline citations (upstream @ `dsh-v0.2.1-rc.1` = `1600d8a1e140dcde43a1a0941940a0480712c011`, recorded 2026-10-17 — the §1/§2/§8/§9 amendments above; every other row stays at its recorded ref, kept as history):

| Path | Lines used |
|---|---|
| `packages/sdk/protocol/src/types.ts` | 62-65, 68-71, 74-77, 80-83, 86-88, 137-142, 145-153 |
| `packages/sdk/server/src/server.ts` | 103-147, 188, 222-231, 240-257, 270-273, 280-283, 349-371 |
| `packages/sdk/client/src/api.ts` | 113, 185, 195 |
| `packages/sdk/client/src/client.ts` | 305, 314, 324, 328 |
| `packages/subagent/subagent-dsh-sdk/src/run.ts` | 335 |
| `python/sdk/src/deepseek_harness/api.py` | 124-131, 148-151, 153-156 |
| `python/sdk/src/deepseek_harness/client.py` | 191-196, 199-205, 208-214 |

Re-verification rule: if upstream advances past `dsh-v0.2.1-rc.1`, re-run the greps behind §2, §3, §5.1, §5.3, and §6.3 against the new ref before restating any line here. A moved line number is not a contract change; a changed rule is. Re-baselined 2026-10-17 at `dsh-v0.2.1-rc.1` (`1600d8a1e1`): all 25 wire §10 rows re-ran green (Task 1 report §A — moved line numbers only, no changed rule). Expected outputs at this ref: the request map at `packages/sdk/protocol/src/types.ts:145-153` with seven members, the four additions at `:148-151` (grep: `git grep -n "session/resume\|session/wait\|session/working-directory" dsh-v0.2.1-rc.1 -- packages/sdk/protocol/src/types.ts`); `serverInfo` still matches the fixed `name` / `version` literals at `packages/sdk/server/src/server.ts:188`; `ContentBlockMap` at `packages/llm/llm/src/types.ts:137-144` with the seven members of §5.1.1 and `ImageBlock.offloaded?: true` at `:88`; no `tool-result` map member and no `ToolResultBlock` anywhere under `packages/llm`; tool results as message-level `role: 'tool'` at `packages/llm/llm/src/message.ts:299-305`; `SESSION_FORMAT_VERSION = 4` at `packages/core/session/src/types.ts:90`. The 2026-09-24 `dsh-v0.1.7-rc.1` expectations above remain history; the frozen `c389f96bf3` table remains the frozen-basis record.

Re-baseline citations (upstream @ `dsh-v0.2.2-rc.1` = `66491b05e3f05ad35bcdd4f6cd7ed26041d9e3db`, 2026-11-04; recorded 2026-11-06 — the §1/§2/§3/§6/§7.7/§8 amendments above; every earlier table stays at its recorded ref, kept as history):

| Path | Lines used |
|---|---|
| `packages/sdk/protocol/src/types.ts` | 18-33, 52-57, 59-62, 71-96, 78-90, 99-113, 119-122, 125-128, 131-146, 148-191, 193-207, 210-219, 239-242 |
| `packages/sdk/server/src/server.ts` | 59-73, 86, 130-144, 171-179, 185-187, 188-196, 197-215, 223-263, 270-289, 297-340, 440-449, 500-541, 568-590 |
| `packages/sdk/server/src/user-questions.ts` | 41 |
| `packages/sdk/server/src/query-activity.ts` | 154 |
| `packages/sdk/client/src/api.ts` | 115, 236, 246, 260-265 |
| `packages/sdk/client/src/client.ts` | 368-370, 377-379, 387-389, 590-598 |
| `packages/sdk/client/src/types.ts` | 24-55, 58-71, 74-85 |
| `packages/core/session/src/types.ts` | 90, 206-235 |
| `packages/core/agent/src/runtime-types.ts` | 129-136 |
| `packages/subagent/subagent/src/types.ts` | 233-244 |
| `packages/subagent/subagent-dsh-sdk/src/run.ts` | 335 |
| `python/sdk/src/deepseek_harness/api.py` | 14-41, 44-53, 179-186, 204-207, 209-212, 215-237, 298-315, 318-334 |
| `python/sdk/src/deepseek_harness/client.py` | 174-175, 180-199, 201-218, 220-226, 228-241, 243-250, 252-259 |
| `python/sdk/tests/test_client.py` | 968, 990, 994 |

Re-verification rule (re-anchored 2026-11-06): if upstream advances past `dsh-v0.2.2-rc.1`, re-run the greps behind §2, §3, §5.1, §5.3, §6.1–§6.4, §7.7, and §8 against the new ref before restating any line here. A moved line number is not a contract change; a changed rule is. Re-baselined 2026-11-06 at `dsh-v0.2.2-rc.1` (`66491b05e3`): **29 wire rows — 27 PASS / 2 FAIL (fact)** (Task 1 report §1; Task 1 review confirms the counts), the two changed facts being the `turn/end` vocabulary and Python's `run()` routing, both restated above as F-1/F-2; the parallel launch inventory is **22 rows — 20 PASS / 2 FAIL (moved)**. One drift correction is recorded with them: `forked` was already present at the `dsh-v0.2.1-rc.1` baseline, so the 2026-10-17 re-verification missed a pre-existing kind rather than this tag adding one (F-1). Expected outputs at this ref: the request map at `packages/sdk/protocol/src/types.ts:210-219` with eight members and `session/query` at `:213`; the notification map at `:193-207` with six names; `serverInfo` still matches the fixed `name` / `version` literals at `packages/sdk/server/src/server.ts:262`; `SESSION_FORMAT_VERSION = 4` at `packages/core/session/src/types.ts:90`; `ContentBlockMap` at `packages/llm/llm/src/types.ts:144-152` with the seven §5.1.1 members.
