//! # deepseek-harness-sdk
//!
//! Low-level Rust client for the official
//! [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness)
//! runtime: typed errors, wire-protocol types, a line transport, and a
//! `HarnessClient` that spawns the runtime process and speaks its stdio
//! JSON-RPC 2.0 protocol.
//!
//! This crate contains no agent, LLM, or persistence logic — the runtime
//! process does all of that. It ships the low-level transport client
//! ([`HarnessClient`]) and, on top of it, the Python-parity high-level
//! surface ([`DeepSeekHarness`] / [`Session::run`] / [`RunResult`]).
//!
//! # Compatibility
//!
//! The **Python** SDK surface is the alignment baseline for types and errors
//! that leak into the public API. [`RunResult`] mirrors Python's five fields
//! exactly (`session_id`, `final_response`, `finish_reason`, `events`,
//! `notifications`) — there is no `session_root`, which upstream removed and
//! asserts its absence. TypeScript's `RunResult` carries the same fields under
//! camelCase names, including `finishReason: string | null`; Rust follows
//! Python's snake_case five-field set:
//!
//! | Field | Python | TypeScript | Rust (this crate) |
//! |---|---|---|---|
//! | `session_id` / `sessionId` | yes | yes | [`RunResult::session_id`] |
//! | `final_response` / `finalResponse` | yes | yes | [`RunResult::final_response`] |
//! | `finish_reason` / `finishReason` | yes | yes | [`RunResult::finish_reason`] |
//! | `events` (root session only) | yes | yes | [`RunResult::events`] |
//! | `notifications` (root + descendants) | yes | yes | [`RunResult::notifications`] |
//! | `session_root` | no (removed) | no | does not exist |
//!
//! (The table is mirrored in the crate README, `### RunResult`; keep the two
//! copies in sync.)
//!
//! # Environment injection
//!
//! [`DeepSeekHarness::start`] boots the runtime under the configured
//! `profile` (`dsh --profile <name> [--patch <path>]...`) and injects the
//! resolved `DSH_HOME`, the caller's `Config::env` entries, and
//! `DEEPSEEK_BASE_URL` / `DEEPSEEK_API_KEY` when configured; the parent
//! environment is otherwise inherited wholesale. The caller's `DSH_HOME`
//! is an input to resolution, not a post-resolution override: it is
//! excluded from the verbatim passthrough, so the child always receives
//! the resolved absolute, `~`-expanded home. The crate never writes
//! `DSH_CORDIS_CONFIG`, `DSH_SESSION_ROOT`, or `DSH_CWD` — none has a
//! reader upstream — and filters them out of `Config::env` as well.
//!
//! The runtime binary is bring-your-own (Plan A): [`DeepSeekHarness::start`]
//! resolves it from `Config::dsh_bin` or the `DSH_RUNTIME_BIN` environment
//! variable. This crate never downloads or bundles a runtime — see
//! <https://github.com/deepseek-ai/deepseek-harness> for the official runtime
//! and its sources.
//!
//! # Platform support
//!
//! The crate itself is pure Rust and platform-light; the consumed runtime
//! decides the platform matrix. Upstream publishes the runtime for **5
//! targets**: Linux x64, Linux arm64, macOS arm64, macOS x64, and Windows
//! x64.
//!
//! On Windows, [`Config::dsh_bin`] must point at a directly executable
//! `.exe`. The npm-published CLI installs `.cmd`/`.ps1` script shims, which
//! this crate rejects with [`Error::Config`] before spawn because it never
//! launches through a shell. The runtime child is started with
//! `CREATE_NO_WINDOW`, and the close ladder force-terminates it after the EOF
//! grace instead of sending SIGTERM (see [`HarnessClient::close`]).
//!
//! # Process lifecycle
//!
//! Every runtime is contained: Unix children lead their own process group and
//! Windows children belong to a kill-on-close Job Object, so close and drop
//! reach descendants as well as the direct child. [`ProcessMonitor`], obtained
//! from [`HarnessClient::process_monitor`] or
//! [`DeepSeekHarness::process_monitor`], is a cloneable observer that does not hold the client lock: it reports
//! the pid, running/exit state, exit wait, retained stderr tail, and live
//! stderr. [`ClosePolicy::Forced`] through `close_with` stops the runtime tree
//! immediately; `close` remains the graceful ladder. The startup
//! `serverInfo` is retained by `server_info` on both client layers.
//!
//! The default crate owns a headless SDK-profile runtime. The optional
//! `attach` feature adds a separate web adapter (`AttachClient` /
//! `AttachConfig`) that reads a DSH web application the user already runs over
//! its loopback HTTP Remote API and authenticated `/api/remote.mux` WebSocket;
//! it does not change `DeepSeekHarness` or the stdio method set. See
//! `.agents/specs/architecture/overview.md`,
//! `.agents/specs/api/dsh-web-remote-attach.md`, and
//! `.agents/adr/implemented/architecture/2026-12-21-optional-web-remote-attach.md`.
//!
//! # Deliberate divergences
//!
//! The divergences below are deliberate and documented (wire spec §7); a
//! contributor must not "fix" one back to reference behaviour without a
//! superseding spec decision:
//!
//! - **`DSH_HOME` fallback** — the crate resolves `~/.dsh` where Python
//!   raises `ValueError`.
//! - **No client-directed request API** — Python exposes `next_request` /
//!   `respond` / `notify`; the crate exposes none (the runtime emits no
//!   client-directed requests; they are auto-answered `-32601`). Non-goal,
//!   not a gap.
//! - **Stricter malformed-notification policy** — a `session.event` /
//!   `session.status` whose payload fails its shape check fails the run
//!   with `Error::SdkProtocol`; Python silently skips a malformed
//!   event/status. This converts a silent hang into a typed failure and is
//!   **not** Python parity.
//! - **Strict `serverInfo.name` equality** — `initialize` requires the
//!   identity to be exactly `deepseek-harness-sdk-runtime`; an upstream
//!   rename fails loudly instead of being silently accepted.
//! - **No `run()` convenience, no lazy start** — the crate requires an
//!   explicit [`DeepSeekHarness::start`]; Python and the TypeScript SDK can
//!   start lazily on first use. Non-goal, not a gap.
//! - **`session/wait` wrapper** — [`Session::wait`] /
//!   [`HarnessClient::wait_for_session`] wrap upstream's `session/wait`
//!   request, which neither the Python nor the TypeScript reference SDK
//!   exposes publicly (wire spec §1/§2/§7.8/§8;
//!   `.agents/adr/implemented/architecture/2026-12-21-session-observation-and-wait.md`).
//!   The wait is unbounded by [`Config::request_timeout`], matching
//!   [`Session::run`]'s unbounded receipt and idle waits.
//!
//! # Non-goals
//!
//! - **No cancellation**: there is no session-close / cancel RPC.
//!   [`Session::run`] waits for root `idle`; closing the harness mid-turn
//!   abandons the turn.
//! - (The README's Known limitations list the remaining non-goals: no
//!   runtime binary delivery / bundling / download, no version
//!   negotiation.)

pub mod api;
#[cfg(feature = "attach")]
pub mod attach;
pub mod client;
pub mod error;
mod platform;
pub mod protocol;
pub mod runtime;
pub mod transport;

pub use api::{extract_finish_reason, DeepSeekHarness, Input, RunResult, Session};
#[cfg(feature = "attach")]
pub use attach::{
    AttachClient, AttachConfig, AttachError, FollowHandle, FollowOptions, SessionSummary,
};
pub use client::{
    ClientTimeouts, ClosePolicy, HarnessClient, LaunchSpec, NotificationSubscription, ProcessExit,
    ProcessMonitor, ProcessStatus, StderrSubscription,
};
pub use error::Error;
pub use protocol::{
    ContentBlock, Dimensions, FileAttachmentRef, ImageAttachmentRef, IncomingFrame,
    IncomingRequest, InitializeParams, InitializeResult, JsonRpcErrorBody, JsonRpcId,
    JsonRpcResponse, JsonRpcResponseOutcome, Notification, ServerInfo, SessionEventNotification,
    SessionPromptParams, SessionPromptResult, SessionResumeParams, SessionStatusNotification,
    SessionWaitParams, SessionWorkingDirectoryParams, SessionWorkingDirectoryResult,
    SessionWorkingDirectorySetParams, SubagentFinishedNotification, SubagentStartedNotification,
};
pub use runtime::Config;
pub use transport::JsonRpcLineTransport;
