//! The spawn/request surface: [`HarnessClient`], [`LaunchSpec`],
//! [`ClientTimeouts`], and the public request helpers.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{broadcast, oneshot, Notify};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::error::Error;
use crate::platform::ProcessGuard;
use crate::protocol::{
    ContentBlock, InitializeParams, InitializeResult, ServerInfo, SessionPromptParams,
    SessionPromptResult, SessionResumeParams, SessionWaitParams, SessionWorkingDirectoryParams,
    SessionWorkingDirectoryResult, SessionWorkingDirectorySetParams,
};
use crate::transport::{write_frame, JsonRpcLineTransport};

use super::process::ProcessMonitor;
use super::read_loop::{read_loop, stderr_loop, ReadContext};
use super::session_tree::ParentMap;
use super::subscription::NotificationSubscription;
use super::{
    closed_error, lock, try_register_pending, NotificationsProducer, PendingRequests, SharedState,
    StderrProducer, DEFAULT_BROADCAST_CAPACITY,
};

/// The environment keys the crate MUST never write into the child
/// environment, under any configuration (spec §4.2). None has a reader
/// upstream: the bundled `cordis.yml` consuming `DSH_CORDIS_CONFIG` was
/// deleted, sessions live under `$DSH_HOME/sessions`, and the workspace cwd
/// reaches the runtime through `initialize.cwd` (spec §4.2 evidence).
///
/// Enforced at the spawn layer — the child inherits the parent environment
/// wholesale, so the keys are stripped from the inherited env here — and in
/// the compose filter (`crate::runtime::compose_env_with_home`).
pub(crate) const FORBIDDEN_ENV_KEYS: [&str; 3] =
    ["DSH_CORDIS_CONFIG", "DSH_SESSION_ROOT", "DSH_CWD"];

/// How to launch the runtime process (the official
/// `deepseek-harness-sdk-runtime` binary).
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    /// Path to (or name of) the runtime executable.
    ///
    /// On Windows this must be directly executable (typically an `.exe`):
    /// known script shims and Node.js scripts are rejected with
    /// [`Error::Config`] before `CreateProcess`.
    pub program: PathBuf,
    /// Extra command-line arguments passed to the runtime.
    pub args: Vec<OsString>,
    /// Environment overrides; the parent environment is inherited and these
    /// entries are layered on top.
    pub envs: HashMap<String, String>,
    /// Working directory for the runtime process, when set.
    pub cwd: Option<PathBuf>,
}

/// Timeout ladder for requests and the close sequence.
///
/// Defaults follow the TypeScript client (`shutdownTimeoutMs` 1000 /
/// `disposeEofGraceMs` 6000 / `disposeGraceMs` 3000). The longer EOF grace
/// gives the runtime time to flush durable state after stdin closes.
#[derive(Debug, Clone, Copy)]
pub struct ClientTimeouts {
    /// Bound for the `initialize` handshake request only (spec §6.4).
    /// `None` waits indefinitely. The activity interval and
    /// `session/prompt` keep using [`ClientTimeouts::request_timeout`]
    /// (Python parity: `initialize_timeout_seconds` vs
    /// `request_timeout_seconds`). The high-level
    /// [`Config::initialize_timeout`](crate::runtime::Config::initialize_timeout)
    /// carries the Python-parity 30 s default and is copied here by
    /// [`DeepSeekHarness::start`](crate::api::DeepSeekHarness::start).
    pub initialize_timeout: Option<Duration>,
    /// Per-request response deadline for ordinary requests
    /// ([`HarnessClient::request`], `session/prompt`, `session/resume`, and
    /// `session/working-directory/get` / `set`). `None` waits indefinitely
    /// (the Python SDK default). `initialize` uses
    /// [`ClientTimeouts::initialize_timeout`], cooperative `shutdown` is
    /// bounded by [`ClientTimeouts::shutdown_timeout`], and `session/wait`
    /// waits unboundedly to match `Session::run`. There is no wire-level
    /// cancellation: on timeout the client abandons the wait and removes the
    /// pending entry, while the server-side work still runs until close.
    pub request_timeout: Option<Duration>,
    /// Bound for the cooperative `shutdown` request during [`HarnessClient::close`].
    pub shutdown_timeout: Duration,
    /// How long to wait for the runtime to exit after stdin EOF before
    /// escalating to SIGTERM on Unix or forced termination on Windows.
    pub eof_grace: Duration,
    /// How long to wait for the runtime to exit after SIGTERM before
    /// escalating to SIGKILL. Unix only: Windows has no SIGTERM tier and
    /// force-terminates after [`ClientTimeouts::eof_grace`].
    pub term_grace: Duration,
}

impl Default for ClientTimeouts {
    fn default() -> Self {
        Self {
            initialize_timeout: None,
            request_timeout: None,
            shutdown_timeout: Duration::from_secs(1),
            eof_grace: Duration::from_secs(6),
            term_grace: Duration::from_secs(3),
        }
    }
}

/// Low-level JSON-RPC client for the DeepSeek Harness SDK runtime over
/// subprocess stdio.
///
/// A spawned client owns a read-loop task that parses stdout frames into
/// responses (resolving the matching pending request), notifications (fanned
/// out to subscriptions), and client-directed server requests (answered with
/// `-32601`, mirroring the reference transport — the DSH server currently
/// sends none, so this path is defensive).
#[derive(Debug)]
pub struct HarnessClient {
    /// The runtime process. Locked for non-blocking exit polls and the close
    /// ladder; `None` once closed.
    pub(super) child: Option<Arc<tokio::sync::Mutex<Child>>>,
    /// Shared stdin write half. The read loop holds only a [`Weak`] reference
    /// so dropping this (stdin EOF) actually closes the runtime's stdin.
    pub(super) stdin: Option<Arc<tokio::sync::Mutex<ChildStdin>>>,
    /// In-flight requests by request id (uuid-v4 string).
    pub(super) pending: PendingRequests,
    /// `subagent.started` parent→child session edges (client-side tree).
    pub(super) parent_map: Arc<Mutex<ParentMap>>,
    /// Shared client state (exit code, closed flag, stderr tail).
    pub(super) state: Arc<Mutex<SharedState>>,
    /// Process-status and stderr observer that does not hold the client lock,
    /// safe to retain after the client closes or is dropped.
    pub(super) process: ProcessMonitor,
    /// Process-tree ownership for the lifetime of the child: a Unix process
    /// group or a Windows kill-on-close Job Object.
    pub(super) process_guard: Option<ProcessGuard>,
    /// Live stderr producer; dropped on every teardown path so subscribers
    /// observe the stream closing.
    pub(super) stderr: StderrProducer,
    /// Shared notification broadcast producer; `None` (inside the inner
    /// `Option`) after close or read-loop EOF, which closes the channel and
    /// resolves any parked `NotificationSubscription::recv()` with
    /// [`Error::TransportClosed`]. Shared with the read loop so the EOF
    /// path can drop the original `Sender` (mirroring `close()`'s
    /// `finish_teardown`) — see [`NotificationsProducer`](super::NotificationsProducer).
    pub(super) notifications: super::NotificationsProducer,
    /// The stdout read-loop task, joined by [`HarnessClient::close`].
    pub(super) read_task: Option<JoinHandle<()>>,
    /// The stderr-capture task.
    pub(super) stderr_task: Option<JoinHandle<()>>,
    /// The configured timeout ladder.
    pub(super) timeouts: ClientTimeouts,
}

impl HarnessClient {
    /// Spawn the runtime process with a default 4096-notification broadcast
    /// capacity and start reading its stdout.
    ///
    /// # Tokio runtime requirement
    ///
    /// This function starts background Tokio tasks ([`tokio::spawn`]) and
    /// takes the subprocess's stdio halves, so it MUST be called from within
    /// an active Tokio runtime — typically a `#[tokio::main]` function or a
    /// `#[tokio::test]`. Called from outside a runtime it panics (no reactor
    /// is running) and the returned client is unusable.
    ///
    /// The runtime's stderr is captured to a bounded 400-line tail (not
    /// inherited) and embedded in transport/close diagnostics. On Windows the
    /// child is started with `CREATE_NO_WINDOW`, so an embedding GUI app does
    /// not receive a console window.
    pub fn spawn(spec: LaunchSpec, timeouts: ClientTimeouts) -> Result<Self, Error> {
        Self::spawn_with_broadcast_capacity(spec, timeouts, DEFAULT_BROADCAST_CAPACITY)
    }

    /// Like [`HarnessClient::spawn`], with an explicit broadcast capacity for
    /// the notification channel (the `Lagged(n)` drop-oldest behavior is
    /// documented on [`NotificationSubscription`]).
    ///
    /// Like [`HarnessClient::spawn`], this MUST be called from within an
    /// active Tokio runtime (typically `#[tokio::main]` / `#[tokio::test]`):
    /// the spawn functions start background tasks and panic outside a
    /// runtime.
    pub fn spawn_with_broadcast_capacity(
        spec: LaunchSpec,
        timeouts: ClientTimeouts,
        broadcast_capacity: usize,
    ) -> Result<Self, Error> {
        // Low-level callers bypass `resolve_runtime`, so enforce the same
        // Windows launch-target preflight at the spawn boundary.
        crate::platform::validate_launch_program(&spec.program)?;
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .envs(&spec.envs)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Spec §4.2: the three forbidden keys MUST NOT reach the child under
        // any configuration. The override set filters them from
        // `Config::env`, but the child also inherits the parent environment
        // wholesale — strip them here so a parent-exported
        // `DSH_CORDIS_CONFIG` / `DSH_SESSION_ROOT` / `DSH_CWD` can never
        // leak into the runtime (AC1). The rest of the parent env is
        // inherited untouched (no `env_clear`).
        for key in FORBIDDEN_ENV_KEYS {
            command.env_remove(key);
        }
        if let Some(cwd) = &spec.cwd {
            command.current_dir(cwd);
        }
        // Make the runtime its own process-group leader so close can signal
        // the tree, not only the direct child.
        #[cfg(unix)]
        command.process_group(0);
        // A GUI/desktop host must not get a console flash from the runtime
        // child. The runtime is a console-subsystem child; `CREATE_NO_WINDOW`
        // suppresses its console window while its piped stdio stays available.
        #[cfg(windows)]
        command.creation_flags(crate::platform::RUNTIME_CREATION_FLAGS);
        // A spawn failure — including ENOENT for a configured-but-missing
        // program — is an I/O error (spec §7). `Error::RuntimeNotFound` is
        // reserved for "no runtime could be resolved" (spec §8), which
        // `resolve_runtime` reports before spawn.
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => return Err(Error::Io(err)),
        };
        let pid = match child.id() {
            Some(pid) => pid,
            None => {
                let _ = child.start_kill();
                return Err(Error::Io(std::io::Error::other(
                    "spawned runtime has no process id; it exited before containment could be applied",
                )));
            }
        };
        let process_guard = match ProcessGuard::attach(&child) {
            Ok(guard) => guard,
            Err(err) => {
                let _ = child.start_kill();
                return Err(err);
            }
        };
        let stdin = child
            .stdin
            .take()
            .expect("stdin was piped; take cannot fail");
        let stdout = child
            .stdout
            .take()
            .expect("stdout was piped; take cannot fail");
        let stderr_pipe = child
            .stderr
            .take()
            .expect("stderr was piped; take cannot fail");

        let pending = Arc::new(Mutex::new(HashMap::new()));
        let parent_map = Arc::new(Mutex::new(ParentMap::new()));
        let state = Arc::new(Mutex::new(SharedState::default()));
        let (notifications, _) = broadcast::channel(broadcast_capacity.max(1));
        let (stderr_tx, _) = broadcast::channel(DEFAULT_BROADCAST_CAPACITY.max(1));
        let stderr_producer: StderrProducer = Arc::new(Mutex::new(Some(stderr_tx)));
        let process = ProcessMonitor::new(pid, Arc::clone(&state), Arc::clone(&stderr_producer));
        // The original `Sender` lives inside a shared `NotificationsProducer`
        // (an `Arc<Mutex<Option<Sender>>>`) so every teardown path — the read
        // loop's EOF tail, `close()`, and `Drop` — can drop it by setting the
        // inner to `None`. This closes the broadcast channel: a `recv()` parked
        // in `Receiver::recv().await` then resolves with `RecvError::Closed` →
        // `Error::TransportClosed` (the documented contract). The read loop
        // receives a clone of the `Arc`; subscriptions only *subscribe* to the
        // shared `Sender` (under the mutex) and keep the resulting `Receiver`,
        // never a `Sender` — so no subscription can hold the channel open.
        let notifications: NotificationsProducer = Arc::new(Mutex::new(Some(notifications)));

        let stdin_shared = Arc::new(tokio::sync::Mutex::new(stdin));
        let child_shared = Arc::new(tokio::sync::Mutex::new(child));

        let stderr_done = Arc::new(Notify::new());
        let read_ctx = ReadContext {
            stdin: Arc::downgrade(&stdin_shared),
            child: Arc::downgrade(&child_shared),
            pending: Arc::clone(&pending),
            parent_map: Arc::clone(&parent_map),
            notifications: Arc::clone(&notifications),
            state: Arc::clone(&state),
            process: process.clone(),
            stderr_done: Arc::clone(&stderr_done),
        };
        let read_task = tokio::spawn(async move {
            let transport = JsonRpcLineTransport::new(stdout, tokio::io::sink());
            read_loop(transport, read_ctx).await;
        });

        let stderr_state = Arc::clone(&state);
        let stderr_producer_task = Arc::clone(&stderr_producer);
        let stderr_task = tokio::spawn(async move {
            stderr_loop(stderr_pipe, stderr_state, stderr_done, stderr_producer_task).await
        });

        Ok(Self {
            child: Some(child_shared),
            stdin: Some(stdin_shared),
            pending,
            parent_map,
            state,
            process,
            process_guard: Some(process_guard),
            stderr: stderr_producer,
            notifications,
            read_task: Some(read_task),
            stderr_task: Some(stderr_task),
            timeouts,
        })
    }

    /// A cloneable observer for the runtime child's process lifecycle and
    /// stderr.
    ///
    /// The observer does not hold this client's lock and remains usable after
    /// [`HarnessClient::close`] or after the client is dropped: it reports the
    /// final exit status and the retained stderr tail. Use it for PID/status
    /// display, exit notifications, and live stderr.
    #[must_use]
    pub fn process_monitor(&self) -> ProcessMonitor {
        self.process.clone()
    }

    /// The server identity returned by the most recent successful
    /// [`HarnessClient::initialize`].
    ///
    /// The value is retained so a caller can inspect the selected runtime's
    /// `serverInfo` (name/version) after startup. `None` before a successful
    /// handshake.
    #[must_use]
    pub fn server_info(&self) -> Option<ServerInfo> {
        lock(&self.state).server_info.clone()
    }

    /// Send one JSON-RPC request and await its result.
    ///
    /// Allocates a uuid-v4 request id, registers a pending slot, writes the
    /// frame (the pending entry is registered **before** the write so a fast
    /// response cannot be mistaken for an unknown id), and awaits the
    /// response. When [`ClientTimeouts::request_timeout`] is set, the wait is
    /// abandoned on timeout and the pending entry removed — there is no
    /// wire-level cancellation, so server-side work continues. Responses for
    /// unknown ids are dropped. When the runtime is already dead (or spawn
    /// failed), fails fast with the exit code and captured stderr tail.
    pub async fn request(&self, method: &str, params: Option<Value>) -> Result<Value, Error> {
        self.request_with_timeout(method, params, self.timeouts.request_timeout, None)
            .await
    }

    /// [`HarnessClient::request`] with an explicit response deadline and
    /// timeout-diagnostic profile, so the `initialize` handshake can apply
    /// its own bound ([`ClientTimeouts::initialize_timeout`], spec §6.4)
    /// while every other request keeps the generic
    /// [`ClientTimeouts::request_timeout`].
    async fn request_with_timeout(
        &self,
        method: &str,
        params: Option<Value>,
        timeout: Option<Duration>,
        profile: Option<String>,
    ) -> Result<Value, Error> {
        // Fast-fail on a closed or dead runtime, with process context.
        {
            let st = lock(&self.state);
            if st.closed {
                return Err(closed_error(&st, "DeepSeek Harness runtime is not running"));
            }
            if st.exit_code.is_some() || !st.process_status.is_running() {
                return Err(closed_error(&st, "DeepSeek Harness runtime is not running"));
            }
        }
        if let Some(child) = &self.child {
            let mut guard = child.lock().await;
            if let Some(status) = guard.try_wait()? {
                self.process.mark_exit(status.code());
                return Err(closed_error(
                    &lock(&self.state),
                    "DeepSeek Harness runtime is not running",
                ));
            }
        }

        let id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        // Register before writing so a response that races the write is not
        // dropped as an unknown id (reference parity). The insert is paired
        // with a terminal-state re-check under the state lock (same lock order
        // as the read loop's EOF drain), so a runtime death between the
        // fast-fail check above and this insert cannot strand the request:
        // either the insert lands before the drain (covered by it) or the
        // drain ran first and the check here fails fast. The process-status
        // side covers exits recorded without a code.
        if let Some(err) = try_register_pending(&self.pending, &self.state, id.clone(), tx) {
            return Err(err);
        }

        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params.unwrap_or_else(|| json!({})),
        });
        let stdin_arc = match &self.stdin {
            Some(stdin) => stdin.clone(),
            None => {
                lock(&self.pending).remove(&id);
                return Err(closed_error(
                    &lock(&self.state),
                    "DeepSeek Harness runtime is not running",
                ));
            }
        };
        {
            let mut stdin = stdin_arc.lock().await;
            if let Err(err) = write_frame(&mut *stdin, &frame).await {
                drop(stdin);
                lock(&self.pending).remove(&id);
                // The runtime died between the fast-fail check and the write
                // (EPIPE on a closed pipe); surface it with process context.
                return Err(closed_error(
                    &lock(&self.state),
                    &format!("failed to write to DeepSeek Harness runtime: {err}"),
                ));
            }
        }

        let outcome = match timeout {
            Some(duration) => match tokio::time::timeout(duration, rx).await {
                Ok(result) => result,
                Err(elapsed) => {
                    // Timeout abandonment: remove the pending entry so a late
                    // response is dropped; the server-side work continues.
                    lock(&self.pending).remove(&id);
                    return Err(Error::RequestTimeout {
                        // The method stays the exact wire method name (spec
                        // §7); the selected profile, when the handshake had
                        // one, rides in the public `profile` field and is
                        // rendered in the message.
                        method: method.to_string(),
                        source: elapsed,
                        profile,
                    });
                }
            },
            None => rx.await,
        };
        match outcome {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(err),
            Err(_recv) => Err(closed_error(
                &lock(&self.state),
                "DeepSeek Harness runtime is not running",
            )),
        }
    }

    /// Perform the process-wide SDK handshake and validate the server
    /// identity.
    ///
    /// Rejects `max_tokens == 0` (the server requires a positive integer) and
    /// returns [`Error::SdkProtocol`] when `serverInfo.name` is absent or not
    /// `deepseek-harness-sdk-runtime`, or when `version` is absent — the
    /// protocol declares the name wire-stable and has no version negotiation,
    /// so an unexpected identity is a hard protocol error.
    ///
    /// `reasoning_effort` is sent as the wire key `reasoningEffort`;
    /// `None`, empty, and whitespace-only values are dropped by the wire
    /// type itself ([`InitializeParams::reasoning_effort`], spec §6.3), so
    /// this low-level path can never send a blank value. The high-level
    /// path ([`DeepSeekHarness::start`](crate::api::DeepSeekHarness::start))
    /// additionally normalizes
    /// [`Config::reasoning_effort`](crate::runtime::Config::reasoning_effort)
    /// through `Config::reasoning_effort_for_wire`, which drops empty and
    /// whitespace-only values before they reach this call.
    ///
    /// The handshake is bounded by [`ClientTimeouts::initialize_timeout`]
    /// (spec §6.4) — the bound applies to the handshake only, never to
    /// `session/prompt` or the activity interval, which keep using
    /// [`ClientTimeouts::request_timeout`]. On expiry the error is
    /// [`Error::RequestTimeout`]; the high-level
    /// [`DeepSeekHarness::start`](crate::api::DeepSeekHarness::start) path
    /// names the selected profile in the message (spec §7).
    pub async fn initialize(
        &mut self,
        cwd: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
        reasoning_effort: Option<&str>,
        max_tokens: Option<u32>,
    ) -> Result<InitializeResult, Error> {
        self.initialize_with_profile(cwd, provider, model, reasoning_effort, max_tokens, None)
            .await
    }

    /// [`HarnessClient::initialize`] with the selected profile threaded to
    /// the timeout diagnostic (spec §7).
    ///
    /// `pub(crate)` so the high-level
    /// [`DeepSeekHarness::start`](crate::api::DeepSeekHarness::start) path
    /// names the profile in the timeout message while the public low-level
    /// signature stays unchanged.
    pub(crate) async fn initialize_with_profile(
        &mut self,
        cwd: impl Into<String>,
        provider: impl Into<String>,
        model: impl Into<String>,
        reasoning_effort: Option<&str>,
        max_tokens: Option<u32>,
        profile: Option<String>,
    ) -> Result<InitializeResult, Error> {
        if max_tokens == Some(0) {
            return Err(Error::SdkProtocol {
                message: "maxTokens must be a positive integer".into(),
            });
        }
        let params = InitializeParams {
            cwd: cwd.into(),
            provider: provider.into(),
            model: model.into(),
            reasoning_effort: reasoning_effort.map(str::to_string),
            max_tokens,
        };
        let result = self
            .request_with_timeout(
                "initialize",
                Some(serde_json::to_value(params)?),
                self.timeouts.initialize_timeout,
                profile,
            )
            .await?;
        let init: InitializeResult =
            serde_json::from_value(result).map_err(|err| Error::SdkProtocol {
                message: format!("initialize returned no server identity: {err}"),
            })?;
        let name = init.server_info.name.as_deref();
        let version = init.server_info.version.as_deref();
        if name != Some("deepseek-harness-sdk-runtime") || version.is_none() {
            return Err(Error::SdkProtocol {
                message: format!(
                    "initialize returned unexpected server identity: name={name:?}, version={version:?}"
                ),
            });
        }
        lock(&self.state).server_info = Some(init.server_info.clone());
        Ok(init)
    }

    /// Queue one prompt on a session and return its durable inbox message id.
    ///
    /// A `session_id` unknown to the runtime lazily creates the agent+session
    /// pair. A response without a string `messageId` is a protocol error.
    pub async fn session_prompt(
        &self,
        session_id: impl Into<String>,
        blocks: Vec<ContentBlock>,
    ) -> Result<String, Error> {
        let params = SessionPromptParams {
            session_id: session_id.into(),
            content_blocks: blocks,
        };
        let result = self
            .request("session/prompt", Some(serde_json::to_value(params)?))
            .await?;
        let prompt: SessionPromptResult =
            serde_json::from_value(result).map_err(|err| Error::SdkProtocol {
                message: format!("session/prompt returned no message id: {err}"),
            })?;
        Ok(prompt.message_id)
    }

    /// Restore a persisted session, repairing an interrupted final turn.
    ///
    /// Upstream `session/resume` (`packages/sdk/server/src/server.ts` at
    /// `dsh-v0.2.1-rc.1`): the session's stored identity and directory are
    /// kept and no replacement is ever created; a missing, unreadable, or
    /// already-open/opening session is an error response — surfaced here as
    /// [`Error::JsonRpc`], not a transport failure. The result body is
    /// `Record<string, never>`, so it is never parsed: `{}` is success.
    pub async fn resume_session(&self, session_id: impl Into<String>) -> Result<(), Error> {
        let params = SessionResumeParams {
            session_id: session_id.into(),
        };
        self.request("session/resume", Some(serde_json::to_value(params)?))
            .await?;
        Ok(())
    }

    /// Wait for a session's owned tree to become idle.
    ///
    /// Upstream `session/wait` (`packages/sdk/server/src/server.ts` at
    /// `dsh-v0.3.0-rc.3`): the runtime observes an existing SDK-owned session.
    /// An unknown or retired id is an error response ([`Error::JsonRpc`]),
    /// never a newly created session. The result body is `{}` on success.
    /// A later waking input can still resume the session after this resolves.
    ///
    /// This request is intentionally **unbounded** by
    /// [`ClientTimeouts::request_timeout`], matching
    /// [`Session::run`](crate::api::Session::run)'s unbounded receipt and idle
    /// waits. Callers wanting a deadline should wrap the call in
    /// `tokio::time::timeout` — that bounds only the local wait, not the
    /// runtime's work.
    pub async fn wait_for_session(&self, session_id: impl Into<String>) -> Result<(), Error> {
        let params = SessionWaitParams {
            session_id: session_id.into(),
        };
        self.request_with_timeout(
            "session/wait",
            Some(serde_json::to_value(params)?),
            None,
            None,
        )
        .await?;
        Ok(())
    }

    /// Read a session's effective working directory.
    ///
    /// Upstream `session/working-directory/get`
    /// (`packages/sdk/server/src/server.ts` at `dsh-v0.2.1-rc.1`): an
    /// unknown session id creates the Session, a missing directory is
    /// recovered to its origin, and the validated absolute directory is
    /// returned as `{cwd}`. A response without that string is a protocol
    /// error.
    pub async fn get_working_directory(
        &self,
        session_id: impl Into<String>,
    ) -> Result<String, Error> {
        let params = SessionWorkingDirectoryParams {
            session_id: session_id.into(),
        };
        let result = self
            .request(
                "session/working-directory/get",
                Some(serde_json::to_value(params)?),
            )
            .await?;
        let directory: SessionWorkingDirectoryResult =
            serde_json::from_value(result).map_err(|err| Error::SdkProtocol {
                message: format!("session/working-directory/get returned no cwd: {err}"),
            })?;
        Ok(directory.cwd)
    }

    /// Change a session's working directory and return the validated result.
    ///
    /// Upstream `session/working-directory/set`
    /// (`packages/sdk/server/src/server.ts` at `dsh-v0.2.1-rc.1`): a
    /// relative `path` resolves against the Session's current directory; the
    /// session origin and permissions are unchanged. Returns the validated
    /// absolute directory carried as `{cwd}`.
    pub async fn set_working_directory(
        &self,
        session_id: impl Into<String>,
        path: impl Into<String>,
    ) -> Result<String, Error> {
        let params = SessionWorkingDirectorySetParams {
            session_id: session_id.into(),
            path: path.into(),
        };
        let result = self
            .request(
                "session/working-directory/set",
                Some(serde_json::to_value(params)?),
            )
            .await?;
        let directory: SessionWorkingDirectoryResult =
            serde_json::from_value(result).map_err(|err| Error::SdkProtocol {
                message: format!("session/working-directory/set returned no cwd: {err}"),
            })?;
        Ok(directory.cwd)
    }

    /// Subscribe to the notifications of one session and its descendants.
    ///
    /// Descendants are discovered from the client-side `subagent.started`
    /// parent→child edge map: `subagent.started`/`subagent.finished`
    /// notifications pass when their parent session is already in the tree
    /// (or their child session is the root), and session-scoped notifications
    /// pass when their `sessionId` is the root or a discovered descendant.
    /// The filter consults the live edge map, so a child started after the
    /// subscription is matched from its first event onward. The runtime emits
    /// `subagent.started` only for a session whose header `origin` is
    /// `subagent` with a known parent
    /// (`packages/sdk/server/src/server.ts:188-196` at `dsh-v0.2.2-rc.1`), so
    /// an ordinary fork adds no edge and the tree never infers fork lineage.
    ///
    /// A subscription created after close/runtime death is born-failed:
    /// [`NotificationSubscription::recv`] rejects immediately with
    /// [`Error::TransportClosed`]. The producer is shared with the read loop
    /// (see [`NotificationsProducer`](super::NotificationsProducer)), so
    /// once the EOF path, `close()`, or `HarnessClient::drop` has dropped the
    /// `Sender`, the `Option` is `None` and a fresh subscription gets no
    /// `Receiver`.
    pub fn subscribe_session_tree(&self, root: &str) -> NotificationSubscription {
        NotificationSubscription {
            receiver: lock(&self.notifications)
                .as_ref()
                .map(broadcast::Sender::subscribe),
            parent_map: Arc::clone(&self.parent_map),
            state: Arc::clone(&self.state),
            root: root.to_string(),
            lagged: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Notification;

    /// Build a `HarnessClient` skeleton carrying only the fields
    /// `subscribe_session_tree` consults (the producer, parent map, and
    /// state). The task / child / stdin handles are `None`, so dropping the
    /// client aborts no background tasks — but the `Drop` tail still takes the
    /// notification producer.
    fn client_with_notifications(notifications: NotificationsProducer) -> HarnessClient {
        let state = Arc::new(Mutex::new(SharedState::default()));
        let stderr: StderrProducer = Arc::new(Mutex::new(None));
        let process = ProcessMonitor::new(0, Arc::clone(&state), Arc::clone(&stderr));
        HarnessClient {
            child: None,
            stdin: None,
            pending: Arc::new(Mutex::new(HashMap::new())),
            parent_map: Arc::new(Mutex::new(ParentMap::new())),
            state,
            process,
            process_guard: None,
            stderr,
            notifications,
            read_task: None,
            stderr_task: None,
            timeouts: ClientTimeouts::default(),
        }
    }

    #[test]
    fn subscribe_session_tree_with_live_producer_returns_a_live_receiver() {
        // Happy path: the producer is Some, so `subscribe_session_tree`
        // returns a subscription carrying a live `broadcast::Receiver`.
        let (tx, _rx) = broadcast::channel::<Notification>(4);
        let client = client_with_notifications(Arc::new(Mutex::new(Some(tx))));
        let subscription = client.subscribe_session_tree("root");
        assert!(
            subscription.receiver.is_some(),
            "a subscription on a live client must start with a live receiver"
        );
    }

    #[tokio::test]
    async fn subscribe_session_tree_after_producer_dropped_is_born_failed() {
        // After the read loop's EOF path or `close()`'s `finish_teardown`
        // takes the inner `Sender` (sets the producer's inner to `None`),
        // a fresh subscription is born-failed — no `Receiver`, and
        // `recv()` returns `TransportClosed` immediately. This is the doc
        // contract: "A subscription created after close/runtime death is
        // born-failed."
        let client = client_with_notifications(Arc::new(Mutex::new(None)));
        let mut subscription = client.subscribe_session_tree("root");
        assert!(
            subscription.receiver.is_none(),
            "the subscription must be born-failed (no receiver) when the producer was dropped"
        );
        match subscription.recv().await {
            Err(Error::TransportClosed(message)) => {
                assert!(
                    message.contains("DeepSeek Harness runtime closed"),
                    "the closed reason rides in the diagnostics: {message}"
                );
            }
            other => panic!("expected TransportClosed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn drop_without_close_takes_the_producer_and_wakes_a_parked_subscription() {
        // `Drop` takes the notification producer, so a subscription held
        // across a drop-without-close wakes with `TransportClosed`
        // deterministically instead of whenever the aborted read task happens
        // to be dropped. Without the take the channel would stay open — a
        // `Receiver` alone never closes it — and the parked `recv()` would
        // hang.
        let (tx, _rx) = broadcast::channel::<Notification>(4);
        let notifications: NotificationsProducer = Arc::new(Mutex::new(Some(tx)));
        let client = client_with_notifications(Arc::clone(&notifications));
        let mut subscription = client.subscribe_session_tree("root");

        // Park `recv()` on a spawned task so the drop lands while it waits.
        let parked = tokio::spawn(async move { subscription.recv().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !parked.is_finished(),
            "the receiver must still be parked when the client is dropped"
        );

        drop(client);

        assert!(
            lock(&notifications).is_none(),
            "Drop must take the producer so the broadcast channel closes"
        );
        match tokio::time::timeout(Duration::from_secs(2), parked).await {
            // The variant is the contract; the message text is a constant this
            // path sets, so it is not asserted.
            Ok(Ok(Err(Error::TransportClosed(_)))) => {}
            Ok(Ok(Ok(notification))) => {
                panic!("a parked recv delivered a notification: {notification:?}");
            }
            Ok(Ok(Err(other))) => panic!("expected TransportClosed, got {other:?}"),
            Ok(Err(join_err)) => panic!("the parked recv task failed: {join_err}"),
            Err(_elapsed) => {
                panic!("the parked recv never woke after the client was dropped");
            }
        }
    }
}
