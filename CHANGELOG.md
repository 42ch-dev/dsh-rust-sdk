# Changelog

## [Unreleased]

## [0.2.6] - 2026-12-21

### Added
- Add passive session observation to the high-level API: `Session::id()`, synchronous `Session::subscribe()`, and synchronous `DeepSeekHarness::subscribe_session_tree(root)` return the same `NotificationSubscription` used by `Session::run` without sending a prompt.
- Add `Session::wait()` and `HarnessClient::wait_for_session()` for the runtime's `session/wait` request, which observes an already-existing SDK-owned session and rejects an unknown id. `session/wait` is intentionally unbounded by `request_timeout` (matching `Session::run`'s unbounded waits); callers wanting a deadline wrap the call in `tokio::time::timeout`.
- Document the seven-method SDK wire surface, including `session/wait`, in the public READMEs, crate-level docs, and the wire-parity specification.
- Allow concurrent session observation and prompting without an outer lock on `DeepSeekHarness`: `DeepSeekHarness` owns `HarnessClient` directly, ordinary `&self` requests interleave at the internal stdin write mutex (while `close`/`close_with` take `&mut self`), and the low-level session request helpers are relaxed from `&mut self` to `&self`.
- Add the optional `attach` feature: `AttachClient::connect` exchanges a running DSH web harness's launch token at `/connect` for an API cookie, opens the authenticated `/api/remote.mux` WebSocket, and exposes `list_sessions` (`session/list`) plus `follow_session` (`session/follow`, including the opening history snapshot and opt-in assistant streaming frames) as raw frames. A background mux task keeps the socket alive by answering gateway Ping heartbeats, routes concurrent follow streams by `streamId`, bounds and cancels a lagging stream, cancels an active stream when its handle drops, and supports graceful `close`; `request_timeout` bounds `/connect`, the WebSocket handshake, unary calls, and close. The adapter bypasses proxies, rejects base-URL userinfo before the token exchange, validates the `/connect` `Location` against the base loopback origin, strips request URLs from transport errors so the token cannot leak, and keeps the default stdio client and its method set unchanged.
- Add the `#[non_exhaustive]` `AttachConfig` (token redacted in `Debug`), `FollowOptions`, `SessionSummary`, and typed `AttachError` surface (including source-preserving HTTP/WebSocket errors, `Timeout`, `Closed`, and `StreamLagged`), plus `FollowHandle`. Document that only plain loopback `http://` web listeners are accepted (with the attach spec and ADR), add a local mock HTTP + WebSocket integration suite, and keep the environment-gated live test (`DSH_WEB_ATTACH_URL` + `DSH_WEB_ATTACH_TOKEN`).

### Changed
- Run Morning Star corpus linting (`adr` and `specs`, `mstar` profile) in CI via the pinned reusable workflow (`btspoony/mstar-harness` `v5.6.0`).

## [0.2.5] - 2026-12-19

### Added
- Add `ProcessMonitor` (from `HarnessClient::process_monitor()` and `DeepSeekHarness::process_monitor()`): runtime pid, running/exit status, `wait_for_exit()`, the retained stderr tail, and a live `StderrSubscription`.
- Contain the runtime process tree on every platform: Unix runtimes are process-group leaders and Windows runtimes are assigned to a kill-on-close Job Object; forced close and drop terminate descendants as well as the direct child.
- Add `ClosePolicy::{Graceful, Forced}` and `close_with()` on both client layers. `close()` remains the graceful path; `Forced` skips shutdown and grace intervals and immediately terminates the runtime tree.
- Retain and expose the startup `serverInfo` through `HarnessClient::server_info()` and `DeepSeekHarness::server_info()`.
- Publish the terminal process state to all waiters from request, read-loop, close, and teardown paths, and mark forced terminations as non-successful even when a Windows Job Object reports exit code 0.
- Mark a Unix close that escalates past the EOF grace as non-successful even when the runtime catches SIGTERM and exits 0, and make pending-request registration reject every terminal process status, including exits observed without a code.

### Changed
- Move the engineering corpus to the `.agents/` layout: specs under `.agents/specs/<class>/<topic>.md`, knowledge under `.agents/knowledge/`, ADRs under `.agents/adr/`; the root `ARCHITECTURE.md` is now the `architecture/overview.md` spec and `Cargo.toml` packages the specs tree.
- Bring the specs to the five-section skeleton and update every cross-reference to the `.agents/specs/` paths.
- Fix the documentation follow-ups from #35/#36: freeze the process-lifecycle spec, document the Windows Job Object attach window, reword the "lock-free observer" and `vn-code` references, and fix the packaged spec links.
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.2.3-alpha.4`. The wire surface is unchanged: upstream still declares eight request methods and six server-to-client notifications, the crate still sends the same six methods and models four notifications, and the two new optional params (`session/prompt.timeZone`, `session/resume.permissionMode`) are omitted.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-minimal` profiles, and `$DSH_HOME/sessions`), while the CLI's Node floor is now `^24.22.3 || >=26.13.1`; CI runs that exact v24 floor.
- The verified-runtime table records `0.2.3-alpha.4`; no Rust source or public-API change.
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.3.0-rc.1`. The SDK wire surface is unchanged: `packages/sdk/protocol/src` and `packages/sdk/client/src` are byte-identical to `0.2.3-alpha.4`, so the crate still sends the same six methods and models four notifications.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-minimal` profiles, `$DSH_HOME/sessions`, and the same Node floor); the new `sdk-preset` profile is additive and no crate obligation names it.
- The verified-runtime table and both `.mstar/specs/` baselines record `0.3.0-rc.1`; no Rust source or public-API change.
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.3.0-rc.2`. The SDK wire surface is unchanged: `packages/sdk/{protocol,client,server}/src`, `python/sdk`, and `apps/cli/src` are byte-identical to `0.3.0-rc.1`, so the crate still sends the same six methods and models four notifications.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-preset`/`sdk-minimal` profiles, `$DSH_HOME/sessions`, and the same Node floor); the new `cua-mcp` profile is additive and no crate obligation names it.
- The verified-runtime table and both `.mstar/specs/` baselines record `0.3.0-rc.2`; no Rust source or public-API change.
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.3.0-rc.3`. The SDK wire surface is unchanged: `packages/sdk/{protocol,client,server}/src`, `python/sdk`, and `apps/cli/src` are byte-identical to `0.3.0-rc.2`, so the crate still sends the same six methods and models four notifications.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-preset`/`sdk-minimal`/`cua-mcp` profiles, `$DSH_HOME/sessions`, and the same Node floor; only the CLI package version line moved).
- The verified-runtime table and both `.mstar/specs/` baselines record `0.3.0-rc.3`; no Rust source or public-API change.
- `DeepSeekHarness::server_info()` now returns an owned `ServerInfo` clone, matching the owned return of `HarnessClient::server_info()` (which stays `Option<ServerInfo>` until initialization succeeds).

### Fixed
- Windows and macOS now run the crate's build, clippy, and test gates in CI alongside Linux; the suite no longer assumes POSIX absolute paths or Unix-only error kinds.
- On Windows, runtime script targets are rejected before launch with an actionable `Error::Config`: npm's `.cmd`/`.ps1` shims, Node.js scripts, and extensionless non-PE shims cannot be started without a shell. Point `Config::dsh_bin` / `DSH_RUNTIME_BIN` at a directly executable runtime `.exe`.
- The runtime child is launched with `CREATE_NO_WINDOW` on Windows, so an embedding GUI or desktop app does not receive a console window.
- Windows close behavior is documented and tested: there is no SIGTERM tier; cooperative shutdown and stdin EOF are attempted first, then the child is force-terminated.
- Spontaneous runtime death on Windows now reliably carries the child exit code into EOF-path transport diagnostics.

## [0.2.4] - 2026-11-06

### Changed
- The verified runtime baseline moved to `@deepseek-ai/dsh@0.2.2-rc.1`, and both frozen contracts — the wire-parity surface and the launch contract — were re-baselined against it. The wire delta is additive: upstream now declares eight request methods while this crate still sends the same six, and `session/query`, `approval/request`, and `user-question/ask` stay deliberately unwrapped, so a leading `/` in run input is still sent to the model as prompt text rather than executed as a native command.
- Two documented facts were corrected, with no public-API change: upstream declares six server-to-client notifications while the crate still models four, `subagent.started` is emitted only for subagent-origin sessions (an ordinary fork therefore adds no tree edge), and a resumed session takes the initialized provider/model route instead of its stored selection, where a stored reasoning effort survives only when both match. The two added notification names reach the crate only through its unknown-method path.
- The runtime's install floor is documented as Node `>= 24.9.0`. The crate still installs, downloads, and versions nothing, so a caller below that bound sees the runtime's own engine failure rather than a crate error.

## [0.2.3] - 2026-10-17

### Added
- `DeepSeekHarness::resume_session` restores a persisted session and returns a handle bound to its id: the stored identity and directory are kept, an interrupted final turn is repaired without sending input, and no replacement session is created. A missing, unreadable, or already-open/opening session is an error.
- `Session::get_working_directory` returns the session's effective working directory as a validated absolute path. An unknown session id creates the session, and a missing directory is recovered to its origin.
- `Session::set_working_directory` changes the session's working directory and returns the validated absolute path; a relative path resolves against the session's current directory, and the session origin and permissions are unchanged.
- `HarnessClient` carries the matching `resume_session`, `get_working_directory`, and `set_working_directory` methods for direct wire-level use.

### Changed
- The CI keyless-runtime-handshake job now verifies the npm route against `@deepseek-ai/dsh@0.2.1-rc.1`. The exact version under test still lives in `.github/workflows/ci.yml`.
- No public-API break.

## [0.2.2] - 2026-09-23

### Changed
- The CI keyless-runtime-handshake job now verifies the npm route against `@deepseek-ai/dsh@0.1.7-rc.1`: the crate's wire and launch contracts were re-verified green against that upstream tag before the pin moved. The exact version under test still lives in `.github/workflows/ci.yml`.
- The fake-runtime suite now locks pass-through of the newest upstream session-event payloads: flattened `role:'tool'` tool results and `developer/message` events flow through parsing, `Session::run` collection, and the notification callback verbatim.
- No public API change.

## [0.2.1] - 2026-09-14

### Changed
- The runtime platform matrix is documented as a pointer to the upstream published wheel list rather than a fixed enumeration, so the targets a consumer is told about stay in step with what upstream actually publishes (Windows x64 included; macOS needs the sibling `-spawn-helper`).

### Fixed
- `RunResult::final_response` now falls back to an earlier root `assistant/message`
  when the last one is malformed (non-object `data` or non-array `content`),
  matching the Python SDK's `final_response` reversed-scan algorithm. The
  previous implementation returned `""` instead of trying an earlier event.
- Corrected the public rustdoc on `RunResult::final_response` and the normative
  spec §6.2, which both incorrectly claimed `final_response` "never falls back
  to an earlier event" while citing the Python source that does fall back.
  The behavior is unreachable from a conformant runtime (which always emits
  `message.content` as a JSON array) but the algorithm and docs now agree.
- `RunResult::final_response` treats a non-string `text` block (including
  `null`) as `""`. That is a recorded divergence from the Python SDK, which
  coerces a truthy non-string via `str()` (`42` → `"42"`, `true` → `"True"`).
  There is no runtime behavior change.
- A `HarnessClient` dropped without an explicit `close()` now closes its notification channel, so a subscription awaiting the next notification returns `Error::TransportClosed` promptly instead of only when the aborted background reader task happens to be torn down. That error reports the closed reason, plus the runtime's exit code and captured stderr tail when they were observed.
- `Config::dsh_bin` is the current runtime-binary override name (renamed from `Config::runtime_bin`; the `DSH_RUNTIME_BIN` environment route is preserved).
- Runtime acquisition now documents all five targets upstream publishes for the
  runtime — **Linux x64, Linux arm64, macOS arm64, macOS x64, and Windows
  x64** — and no longer states that macOS x64 has no wheel. A macOS x64 wheel
  is published, so Route B (the self-contained wheel) works there; Route C
  (build from source) remains the route that reproduces the exact contract
  basis this crate was verified against, and the fallback for any platform with
  no published wheel.
- `Session::run` no longer wedges indefinitely when the runtime dies mid-turn (stdout EOF after `session/prompt` succeeds but before the inbox receipt or root-idle notification arrives). The high-level API surfaces `Error::TransportClosed` with the closed reason and the stderr tail the end-of-stream path captured, plus the exit code when the best-effort poll of the exiting child observed it, as its doc contract always promised ("once the channel (or the client) is closed, `Error::TransportClosed` is returned").
- `NotificationSubscription::recv` parked in `broadcast::Receiver::recv().await` now wakes with `TransportClosed` when the runtime dies spontaneously (stdout EOF without an explicit `close`), instead of hanging forever. The fix shares the original broadcast `Sender` between `HarnessClient` and the read loop and drops it on the read loop's EOF path, so the channel closes and a parked `recv` resolves with `RecvError::Closed`. Subscriptions created after runtime death remain born-failed.

## [0.2.0] - 2026-09-09

### Added
- CI now enforces the changelog-fragment discipline: every PR changing user-visible behavior must add or modify a `.changes/unreleased/` fragment in the same PR; Release-prep output is exempt (recognized by a `release/*` head branch or a diff confined to the paths Release prep writes).
- `AGENTS.md` documents the fragment rule: one fragment per user-visible change (frontmatter `category:` + English bullets), `CHANGELOG.md` is machine-assembled and never hand-edited.
- New `Config` fields `profile` (default `"sdk"`), `patches`, and `dsh_home`.
- `Config::reasoning_effort` — sent on `initialize` as the wire key `reasoningEffort` only when set to a non-empty string, and omitted entirely when unset or blank.
- `Session::run` accepts an `on_notification` callback that observes every notification delivered to the session-tree subscription, in wire order.
- `ContentBlock::File` — the sixth typed block variant, `FileAttachmentRef {attachmentId, name, bytes}`.
- `ImageAttachmentRef::original_dimensions` — carried on the wire as `originalDimensions` so a parsed image block round-trips without loss.
- `DeepSeekHarness::dsh_home` — reads back the resolved absolute home (the same value `Config::resolve_dsh_home` computes).

### Changed
- The npm-published `dsh` CLI (`@deepseek-ai/dsh`) is now documented as a runtime-acquisition route: install it with `npm install -g @deepseek-ai/dsh` and point `DSH_RUNTIME_BIN` at it; the bin is a Node.js script, so Node.js must be on `PATH`.
- The `RuntimeNotFound` hint now names the npm route alongside the bring-your-own and build-from-source routes.
- README Runtime acquisition now documents three runtime routes — the npm CLI (`@deepseek-ai/dsh`, recommended), the platform wheel (self-contained, no Node.js), and build from source — and states that the interactive `dsh` CLI (`@deepseek-ai/dsh`) is the SDK runtime this crate spawns as a subprocess (`dsh --profile sdk`) and speaks to over stdio JSON-RPC.
- The npm-published `dsh` CLI is now the recommended runtime-acquisition route: install it with `npm install -g @deepseek-ai/dsh` and point `DSH_RUNTIME_BIN` at it (the bin is a Node.js script, so Node.js must be on `PATH`).
- The platform wheel is now documented after the npm CLI as the self-contained fallback (no system Node.js at runtime), with the published-target matrix corrected to Linux x64, Linux arm64, macOS arm64, and Windows x64 — macOS x64 is not published, so that platform uses the build-from-source route.
- Building from source is documented as the only route that reproduces the exact contract basis this crate was verified against.
- README Runtime acquisition (Route B) documents the runtime wheel's ripgrep `-rg` sidecar: copy it along when relocating the executable.
- The runtime is launched as `dsh --profile <name>` with ordered `--patch <path>` overlays, not a bare program spawn.
- `DSH_HOME` now resolves by upstream precedence — `Config::dsh_home`, then a non-empty `DSH_HOME` environment variable, then `~/.dsh` (blank counts as unset). Unlike the Python SDK, the crate falls back to `~/.dsh` instead of raising `ValueError`; the resolved absolute home is observable via `Config::resolve_dsh_home`.
- The `initialize` handshake is bounded by `Config::initialize_timeout` (default 30 s; `None` is a deliberate opt-out).
- `Error::RequestTimeout` gained a `profile: Option<String>` field naming the selected DSH profile when the handshake had one, so a wedged `initialize` is diagnosable.

### Removed
- `Config::session_root` is removed; use `Config::dsh_home` — sessions live under the resolved `$DSH_HOME/sessions` instead.
- `Config::cordis_config` and the `DSH_CORDIS_CONFIG` environment injection are removed; use the profile tree (`Config::profile` + `Config::patches`) — no config file is passed to the runtime.
- The `DSH_SESSION_ROOT` and `DSH_CWD` environment injections are removed; sessions live under the resolved `DSH_HOME`, and the workspace directory reaches the runtime as `Config::cwd` (sent as `initialize.cwd`).
- `RunResult::session_root` is dropped with no replacement — upstream removed it and asserts its absence.
- `Config::launch_args_override` is removed; use `Config::dsh_bin` + `Config::profile` + `Config::patches` — the launch is composed from typed fields, not an opaque argv.
- `Config::runtime_bin` is renamed to `Config::dsh_bin` (the `DSH_RUNTIME_BIN` environment override is preserved).
- The bundled `assets/cordis.yml` is removed; use the profile bundle shipped with the runtime instead.
- The `assets/cordis.yml` entry in `Cargo.toml [package] include` is removed; the file no longer exists, and the profile bundle replaces the deleted asset.
- `DEFAULT_CORDIS_YML` and `bundled_default_config_path` are removed; use the profile bundle instead.

## [0.1.0] - 2026-08-17

### Changed
- README install instructions no longer pin a point version: the documented command is a bare `cargo add deepseek-harness-sdk` with a `"*"` dependency line, leaving version selection to the user; the pre-release note keeps only channel-level guidance (explicit `@0.1.0-alpha` style request while on a pre-release line).

## [0.1.0-alpha.2] - 2026-08-17

### Added
- GitHub Workflow release pipeline: dispatch **Release prep** → review one `release v<version>` PR → merging publishes (annotated tag → verify → GitHub Release → crates.io via Trusted Publishing; no registry token, no local `cargo publish`).
- Fragment-driven changelog: user-visible changes accumulate as `.changes/unreleased/` fragments and are assembled into `CHANGELOG.md` by the Release prep run.
- Backfilled `0.1.0-alpha.1` history: `CHANGELOG.md` section, git tag `v0.1.0-alpha.1`, and a GitHub Release for the published crate.

### Fixed
- Release prep now opens a new release PR when a previous PR for the same version was already merged (re-prep after a rollback), instead of failing on `gh pr reopen`.

## [0.1.0-alpha.1] - 2026-08-16

### Added
- Initial release: `deepseek-harness-sdk` is a pure-client Rust SDK that spawns the official DeepSeek Harness (DSH) runtime as a subprocess and speaks its stdio JSON-RPC 2.0 protocol.
- Protocol types with serde 1:1 wire mapping and a merge-extensible `ContentBlock` with unknown-content passthrough; line-framed stdio transport with skip-malformed-lines parity and an oversized-frame guard.
- Low-level `HarnessClient`: request dispatch with timeout abandonment, session-tree tracking from `subagent.started` edges, broadcast notifications, and an unconditional close ladder.
- High-level Python-parity API: `DeepSeekHarness::start`, `Session::run`, and `RunResult` with `finish_reason` and `session_root`.
- Typed errors across the API surface: `Error::SdkProtocol`, `Error::JsonRpc` (preserving `code` and `data`), and `Error::RuntimeNotFound`.
- Published to crates.io as `0.1.0-alpha.1` — install with `cargo add deepseek-harness-sdk@0.1.0-alpha.1` (pre-release versions require an explicit version; a bare `cargo add` does not resolve to a pre-release).
- Bilingual installation-first READMEs (English / 中文) covering the quickstart, runtime acquisition routes, and platform support.
- Bring-your-own runtime (Plan A): the binary is resolved from `Config::launch_args_override` (full argv, verbatim), `Config::runtime_bin`, or the `DSH_RUNTIME_BIN` environment variable — the crate never downloads, bundles, or ships a runtime.
- Bundled default `cordis.yml` injection (byte-identical to the official default) when no `DSH_CORDIS_CONFIG` is set, plus environment injection of `DSH_CWD`, `DSH_SESSION_ROOT`, and model credentials.
- A missing runtime fails fast with `Error::RuntimeNotFound`, whose message names the acquisition routes and points to https://github.com/deepseek-ai/deepseek-harness.

### Compatibility
- `RunResult` follows the Python SDK field set, including `finish_reason` and `session_root` — fields the TypeScript SDK's `RunResult` lacks.
- The wire protocol is pre-release: the runtime identifies as `serverInfo` 0.0.1 with a strict name check and no version negotiation.
- Consumes runtime builds for linux-x64, linux-arm64, and macos-arm64; there is no Windows support (upstream ships no Windows runtime builds).
- No mid-turn cancel or session-close RPC: `Session::run` waits until the root session reports `idle`.
