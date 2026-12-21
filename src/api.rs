//! High-level Python-parity API: [`DeepSeekHarness`], [`Session`], and
//! [`RunResult`].
//!
//! This module layers the Python SDK's `Session::run` activity-interval
//! algorithm on the low-level
//! [`HarnessClient`]: subscribe to the session
//! tree, send `session/prompt`, wait for the durable `agent/inbox/spliced`
//! receipt of the returned message id, collect every tree notification until
//! the **root** session reports `idle`, then derive
//! [`RunResult::final_response`] and [`RunResult::finish_reason`] as the
//! Python SDK does, except the recorded §7.6 text-coercion divergence.
//!
//! [`RunResult`] mirrors the **Python** SDK's five fields exactly
//! (`session_id`, `final_response`, `finish_reason`, `events`,
//! `notifications`; upstream `python/sdk/src/deepseek_harness/api.py:40-46`);
//! the TypeScript SDK's `RunResult` lacks `finish_reason`, and Rust
//! intentionally does not claim TypeScript surface parity.
//!
//! The runtime binary is bring-your-own (Plan A): [`DeepSeekHarness::start`]
//! resolves it from `Config::dsh_bin` or the `DSH_RUNTIME_BIN` environment
//! variable and boots it under the configured `profile` (`dsh --profile
//! <name> [--patch <path>]...`). This crate never downloads or bundles a
//! runtime. The official runtime and its sources live at
//! <https://github.com/deepseek-ai/deepseek-harness>.

use std::path::{Path, PathBuf};

use serde_json::Value;
use uuid::Uuid;

use crate::client::{
    ClosePolicy, HarnessClient, LaunchSpec, NotificationSubscription, ProcessMonitor,
    DEFAULT_BROADCAST_CAPACITY,
};
use crate::error::Error;
use crate::protocol::{ContentBlock, Notification, ServerInfo};
use crate::runtime::{
    compose_env_with_home, env_var_non_empty, resolve_dsh_home_with, resolve_runtime, Config,
};

/// A running DeepSeek Harness instance, Python `DeepSeekHarness` parity.
///
/// Owns the spawned runtime child (via the low-level
/// [`HarnessClient`]) behind an async reader–writer lock: ordinary requests
/// take the shared read path, so sessions created by
/// [`DeepSeekHarness::start_session`] may run, wait, and query concurrently,
/// interleaving at the `session/prompt` write and then waiting on their own
/// subscriptions. Only [`DeepSeekHarness::close`] and
/// [`DeepSeekHarness::close_with`] take the exclusive write path.
#[derive(Debug)]
pub struct DeepSeekHarness {
    client: tokio::sync::RwLock<HarnessClient>,
    /// The resolved absolute harness home this instance was launched with
    /// (spec §3.2.4 observability; the value created at boot and injected
    /// into the child as `DSH_HOME`).
    dsh_home: PathBuf,
    /// Process observer inherited from the client at startup; does not hold the client lock.
    process: ProcessMonitor,
    /// Server identity returned by the handshake.
    server_info: ServerInfo,
}

impl DeepSeekHarness {
    /// Resolve the runtime, compose the env injection set, spawn the
    /// subprocess, and perform the `initialize` handshake.
    ///
    /// `Config::cwd` is resolved absolute (Python `Path(cwd).resolve()`) and
    /// feeds `initialize.cwd`; a nonexistent cwd fails with [`Error::Io`].
    /// The runtime subprocess cwd defaults to the same resolved cwd
    /// (`Config::runtime_cwd` overrides it — Python parity).
    ///
    /// The child env carries the resolved `DSH_HOME`, the caller's
    /// `Config::env` entries, and `DEEPSEEK_BASE_URL` / `DEEPSEEK_API_KEY`
    /// when configured (spec §4). The resolved harness home is created when
    /// absent so a fresh home boots (spec §3.2.5); the selection is
    /// observable through [`Config::resolve_dsh_home`] (spec §3.2.4) and
    /// the instance accessor [`DeepSeekHarness::dsh_home`].
    ///
    /// [`Config::initialize_timeout`] bounds the `initialize` handshake
    /// only (spec §6.4); [`Config::request_timeout`] bounds every other
    /// request, including `session/prompt`; `None` (the default) waits
    /// indefinitely.
    ///
    /// On Windows [`Config::dsh_bin`] must point at a directly executable
    /// `.exe`: the npm CLI's `.cmd`/`.ps1` script shim is rejected with
    /// [`Error::Config`] before spawn.
    ///
    /// On `initialize` failure the close ladder is run before the error
    /// propagates, so the spawned child is never leaked (Python parity).
    pub async fn start(config: Config) -> Result<Self, Error> {
        let launch = resolve_runtime(&config)?;
        // Resolve the harness home once and create it when absent so a
        // fresh home boots (spec §3.2.5); the resolved value is observable
        // through `Config::resolve_dsh_home` (spec §3.2.4) and the instance
        // accessor [`DeepSeekHarness::dsh_home`]. The same value is passed
        // into the compose path, so the created/logged home and the
        // injected child `DSH_HOME` are identical (spec §3.2.3; F7).
        let dsh_home = resolve_dsh_home_with(&config, &env_var_non_empty);
        std::fs::create_dir_all(&dsh_home).map_err(Error::Io)?;
        tracing::info!(dsh_home = %dsh_home.display(), "resolved DSH_HOME");
        let cwd = match &config.cwd {
            Some(path) => path.canonicalize().map_err(Error::Io)?,
            None => std::env::current_dir().map_err(Error::Io)?,
        };
        let spec = LaunchSpec {
            program: launch.program,
            args: launch.args,
            envs: compose_env_with_home(&config, &dsh_home)?
                .into_iter()
                .collect(),
            cwd: Some(config.runtime_cwd.clone().unwrap_or_else(|| cwd.clone())),
        };
        // `Config::initialize_timeout` bounds the handshake only (spec
        // §6.4); `Config::request_timeout` is the Python-parity request
        // deadline (`None` = wait indefinitely); `Config::timeouts`
        // supplies the close-ladder timings.
        let mut timeouts = config.timeouts;
        timeouts.request_timeout = config.request_timeout;
        timeouts.initialize_timeout = config.initialize_timeout;
        let mut client = HarnessClient::spawn(spec, timeouts)?;
        let init = match client
            .initialize_with_profile(
                cwd.to_string_lossy().into_owned(),
                &config.provider,
                &config.model,
                config.reasoning_effort_for_wire(),
                config.max_tokens,
                Some(config.profile.clone()),
            )
            .await
        {
            Ok(init) => init,
            Err(err) => {
                // Python parity: no leaked child. The close ladder is
                // unconditional teardown, so the child is always reaped even
                // when a ladder tier reports a diagnostic error.
                if let Err(close_err) = client.close().await {
                    tracing::debug!(
                        error = %close_err,
                        "close after a failed initialize reported a ladder error; \
                         the child is still reaped"
                    );
                }
                return Err(err);
            }
        };
        let process = client.process_monitor();
        Ok(Self {
            client: tokio::sync::RwLock::new(client),
            dsh_home,
            process,
            server_info: init.server_info,
        })
    }

    /// A cloneable observer for the runtime child's lifecycle and stderr.
    ///
    /// The observer is independent of the client lock and remains usable after
    /// [`DeepSeekHarness::close`]: it exposes the process id, running/exit
    /// status, an exit wait, the retained stderr tail, and a live stderr
    /// subscription. See [`ProcessMonitor`].
    #[must_use]
    pub fn process_monitor(&self) -> ProcessMonitor {
        self.process.clone()
    }

    /// The server identity returned by the successful startup handshake.
    ///
    /// Exposes `serverInfo.name` and `serverInfo.version` from the runtime
    /// (for diagnostics and compatibility reporting). The handshake always
    /// verifies the protocol-required name before `start` returns. Returns an
    /// owned snapshot, matching the owned return of
    /// [`HarnessClient::server_info`].
    #[must_use]
    pub fn server_info(&self) -> ServerInfo {
        self.server_info.clone()
    }

    /// The resolved absolute harness home this instance was launched with
    /// (spec §3.2.4 observability; plan Task 2 accessor). The value is the
    /// home resolved at boot — `Config::dsh_home` → non-empty `DSH_HOME`
    /// (from `Config::env`, then the parent environment) → `~/.dsh`,
    /// normalized absolute with `~` expanded (upstream `resolveDshHome`,
    /// `packages/util/home-paths/src/index.ts:87-91`) — created when
    /// absent and injected into the child as `DSH_HOME` (spec §3.2.3,
    /// §3.2.5).
    pub fn dsh_home(&self) -> &Path {
        &self.dsh_home
    }

    /// Observe a session tree without sending a prompt.
    ///
    /// This is the passive counterpart of the subscription
    /// [`Session::run`] creates internally: the returned
    /// [`NotificationSubscription`] delivers every notification for `root`
    /// and its discovered descendants, in transport order, from this point
    /// onward. It accepts an id that the runtime has not opened yet so a
    /// caller can subscribe before [`DeepSeekHarness::resume_session`].
    ///
    /// A subscription created after the client has closed is born failed,
    /// matching [`HarnessClient::subscribe_session_tree`]. The receiver is
    /// independent of the client lock, so a caller can keep draining it while
    /// issuing requests such as [`Session::wait`]. No prompt is sent and no
    /// session is created by this call.
    ///
    /// [`Session::run`]: Session::run
    #[must_use]
    pub async fn subscribe_session_tree(&self, root: &str) -> NotificationSubscription {
        self.client.read().await.subscribe_session_tree(root)
    }

    /// Shut the runtime down gracefully and reap it (the close ladder).
    ///
    /// On Windows there is no SIGTERM tier: after stdin EOF and the EOF grace
    /// the runtime tree is force-terminated. Use [`DeepSeekHarness::close_with`]
    /// with [`ClosePolicy::Forced`] for an immediate process-tree stop.
    pub async fn close(&mut self) -> Result<(), Error> {
        self.client.write().await.close().await
    }

    /// Close the runtime using an explicit [`ClosePolicy`].
    ///
    /// [`ClosePolicy::Graceful`] is [`DeepSeekHarness::close`];
    /// [`ClosePolicy::Forced`] terminates the runtime tree immediately without
    /// sending `shutdown` or waiting for the EOF grace.
    pub async fn close_with(&mut self, policy: ClosePolicy) -> Result<(), Error> {
        self.client.write().await.close_with(policy).await
    }

    /// Create a session bound to this harness.
    ///
    /// The default session id is `session-<hex>` — Python parity
    /// (`"session-{uuid4().hex}"`), not a bare uuid.
    pub fn start_session(&self, id: Option<String>) -> Session<'_> {
        let session_id = id.unwrap_or_else(|| format!("session-{}", Uuid::new_v4().simple()));
        Session {
            harness: self,
            session_id,
        }
    }

    /// Restore a persisted session and return a handle bound to its id —
    /// Python `DeepSeekHarness.resume_session` parity.
    ///
    /// Upstream `session/resume` (`packages/sdk/server/src/server.ts` at
    /// `dsh-v0.2.2-rc.1`) keeps the stored session identity and directory,
    /// repairs an interrupted final turn without sending input, and never
    /// creates a replacement; a missing, unreadable, or already-open/opening
    /// session is a JSON-RPC error (surfaced as [`Error::JsonRpc`]).
    ///
    /// The initialized route then replaces the restored session's stored
    /// model selection (`server.ts:574-590` at that tag): a stored reasoning
    /// effort survives only when the previous provider and model both equal
    /// the initialized ones, so a caller MUST NOT assume the stored route is
    /// kept.
    ///
    /// The runtime's empty ack carries nothing to parse, so a successful
    /// call yields a [`Session`] handle: no local id validation is applied
    /// (upstream rejects an empty id with a `TypeError`; this crate's
    /// [`DeepSeekHarness::start_session`] does not validate a caller-supplied
    /// id either, and the runtime's own dispatch validation answers an empty
    /// id as a JSON-RPC error).
    pub async fn resume_session(
        &self,
        session_id: impl Into<String>,
    ) -> Result<Session<'_>, Error> {
        let session_id = session_id.into();
        // Share the read path, send, release: the handle borrows the harness,
        // never the client guard, so other sessions keep making progress.
        self.client.read().await.resume_session(&session_id).await?;
        Ok(Session {
            harness: self,
            session_id,
        })
    }
}

/// One SDK session bound to a [`DeepSeekHarness`], Python `Session` parity.
///
/// A cheap handle; a session id unknown to the runtime lazily creates the
/// agent+session pair on the first [`Session::run`].
#[derive(Debug)]
pub struct Session<'a> {
    harness: &'a DeepSeekHarness,
    session_id: String,
}

impl Session<'_> {
    /// The SDK-side session id this handle is bound to.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.session_id
    }

    /// Observe this session tree without sending a prompt.
    ///
    /// Equivalent to [`DeepSeekHarness::subscribe_session_tree`] for this
    /// handle's id. The subscription starts at the call, not at session
    /// creation: notifications emitted earlier are not replayed.
    #[must_use]
    pub async fn subscribe(&self) -> NotificationSubscription {
        self.harness.subscribe_session_tree(&self.session_id).await
    }

    /// Wait for this session and its in-process descendants to stay idle.
    ///
    /// This wraps `session/wait`. The runtime only observes an existing
    /// SDK-owned session, so a handle created by
    /// [`DeepSeekHarness::start_session`] must be materialized first (for
    /// example by [`Session::get_working_directory`]) and a resumed session
    /// must come from [`DeepSeekHarness::resume_session`]. The call does not
    /// send input and does not start a turn, and it shares the harness read
    /// path, so other sessions on the same harness keep making progress while
    /// the wait is pending.
    pub async fn wait(&self) -> Result<(), Error> {
        self.harness
            .client
            .read()
            .await
            .wait_for_session(&self.session_id)
            .await
    }

    /// Run one user turn and wait for the agent to go idle.
    ///
    /// Parity scope: the step sequence below follows the Python SDK's run
    /// algorithm, but it is **not** verbatim parity. This crate posts
    /// `session/prompt`, while both reference SDKs' public `run()` now route
    /// through `session/query` (spec §7.7). A leading `/` in the input is
    /// therefore ordinary prompt text, never a native command, and
    /// `session.query.completed` is never consumed.
    ///
    /// 1. Subscribe to the session tree **before** writing the prompt, so no
    ///    notification for this turn can be missed.
    /// 2. Send `session/prompt` (bounded by [`Config::request_timeout`]).
    /// 3. Wait for the durable `agent/inbox/spliced` receipt whose
    ///    `inserted[].id` equals the returned message id (the field is `id`,
    ///    **not** `messageId`); notifications before the receipt are dropped
    ///    from both `events` and `notifications`.
    /// 4. Collect — from the receipt **inclusive** — every tree notification
    ///    until the **root** session reports `session.status == "idle"`
    ///    (that idle notification is collected too; a non-root idle never
    ///    terminates the run).
    ///
    /// `events` holds root-session `session.event` payloads only;
    /// `notifications` holds every tree notification (root + discovered
    /// descendants, incl. `session.status` / `subagent.*`) in transport
    /// order.
    ///
    /// The wait-for-receipt interval (Phase 1) and the wait-for-idle interval
    /// (Phase 2) are **both unbounded** (Python parity): only the
    /// `session/prompt` request is bounded by [`Config::request_timeout`].
    /// Callers needing a bound should wrap this call in
    /// `tokio::time::timeout`.
    ///
    /// # Bounded notification buffer
    ///
    /// Tree notifications travel a broadcast channel capped at
    /// `DEFAULT_BROADCAST_CAPACITY` (4096) with documented drop-oldest
    /// behavior. If a high-volume tree floods more notifications than fit
    /// between this call's reads, the dropped set can include the inbox
    /// receipt or the root-idle notification this run depends on; rather
    /// than hang forever or return a silently truncated result, the run then
    /// fails fast with [`Error::SdkProtocol`]. A caller expecting very large
    /// bursts can bypass this cap only by using the low-level
    /// [`HarnessClient::spawn_with_broadcast_capacity`] instead of
    /// [`DeepSeekHarness::start`].
    ///
    /// # Malformed payloads
    ///
    /// A `session.event` / `session.status` notification whose payload does
    /// not match the wire shape fails the run with [`Error::SdkProtocol`]
    /// (the payload is logged). The Python SDK raises when it touches a
    /// malformed notification; Rust surfaces the same condition as a typed
    /// error instead of silently dropping an event or misreading the idle
    /// termination.
    ///
    /// # Per-notification callback
    ///
    /// `on_notification` observes **every notification delivered to this
    /// run's session-tree subscription, in wire order** — including
    /// `session.event`, `session.status`, and `subagent.*` — and is invoked
    /// as each notification arrives, not deferred until the run ends. It is
    /// a layer over the existing subscription path, never a second
    /// subscription: the run already owns one tree subscription, and the
    /// callback neither filters nor consumes. Passing `None` behaves
    /// exactly like the no-callback path, and the returned [`RunResult`] is
    /// identical with or without a callback (spec §6.5; upstream
    /// `packages/sdk/client/src/api.ts:150-156,186-200`,
    /// `python/sdk/src/deepseek_harness/api.py:124-131,139-144`).
    ///
    /// The callback is invoked **before** the run's lag gate: a lagged
    /// `recv()` can still return a retained notification, and that
    /// delivered notification is observed even though the run then fails
    /// fast with the lag error instead of trusting a truncated stream.
    ///
    /// The bound is `Fn(&Notification) + Send + Sync`, not `FnMut`: a
    /// caller needing shared mutable state captures an `Arc<Mutex<..>>` by
    /// interior mutability, and [`Session::run`] keeps taking `&self` — the
    /// callback never requires giving up ownership of the session. A panic
    /// in the callback is a caller bug and propagates; the crate does not
    /// swallow it (spec §6.5).
    pub async fn run(
        &self,
        input: Input,
        on_notification: Option<&(dyn Fn(&Notification) + Send + Sync)>,
    ) -> Result<RunResult, Error> {
        let content_blocks = match input {
            Input::Text(text) => vec![ContentBlock::Text { text }],
            Input::Blocks(blocks) => blocks,
        };
        let root = &self.session_id;

        // Python parity: the tree subscription must exist before the request
        // is written, so the receipt (and every following notification) is
        // seen from the first broadcast.
        let client = self.harness.client.read().await;
        let mut subscription = client.subscribe_session_tree(root);
        let message_id = client.session_prompt(root, content_blocks).await?;
        // The subscription owns its broadcast receiver; release the client so
        // concurrent sessions on the same harness can interleave while we
        // wait for the receipt and the root idle.
        drop(client);

        // Phase 1 — the durable inbox receipt of this exact message.
        // Notifications before it are dropped from both `events` and
        // `notifications` (Python parity), but the callback still observes
        // them: it sees every notification the subscription delivers, in
        // wire order (spec §6.5).
        let receipt = loop {
            let notification = subscription.recv().await?;
            // The callback runs before the lag gate: a lagged `recv()` can
            // still return a retained notification, and that delivered
            // notification must be observed even though the run then fails
            // fast on the truncated stream (spec §6.5 rule 1).
            if let Some(callback) = on_notification {
                callback(&notification);
            }
            ensure_no_lag(&mut subscription)?;
            let is_receipt = match notification.session_event() {
                Some(Ok(event)) => {
                    event.session_id == *root && is_inbox_receipt(&event.event, &message_id)
                }
                Some(Err(err)) => {
                    // The notification IS a session.event but its payload is
                    // malformed. It could be the receipt itself — a silent
                    // skip would hang the run forever (the receipt never
                    // matches) — so fail visibly with the payload logged
                    // (Python raises on malformed notifications).
                    tracing::warn!(
                        error = %err,
                        method = %notification.method,
                        payload = ?notification.payload,
                        "malformed session.event during the receipt wait; \
                         Python raises on malformed notifications, Rust fails \
                         with SdkProtocol"
                    );
                    return Err(Error::SdkProtocol {
                        message: format!(
                            "malformed session.event during Session::run (the \
                             inbox receipt could not be confirmed): {err}"
                        ),
                    });
                }
                None => false, // not a session.event (status / subagent.*)
            };
            if is_receipt {
                break notification;
            }
        };

        // Phase 2 — collect from the receipt inclusive until the ROOT
        // session goes idle (that idle notification is collected too, then
        // stop). A non-root idle never terminates the run.
        let mut events = Vec::new();
        let mut notifications = Vec::new();
        let mut notification = receipt;
        loop {
            match notification.session_event() {
                Some(Ok(event)) => {
                    if event.session_id == *root && event.event.is_object() {
                        events.push(event.event);
                    }
                }
                Some(Err(err)) => {
                    // A malformed session.event cannot be classified as root
                    // (or child); it would silently vanish from `events`
                    // while still present in `notifications`. Fail visibly
                    // (Python raises on malformed notifications).
                    tracing::warn!(
                        error = %err,
                        method = %notification.method,
                        payload = ?notification.payload,
                        "malformed session.event during the collection phase; \
                         Python raises on malformed notifications, Rust fails \
                         with SdkProtocol"
                    );
                    return Err(Error::SdkProtocol {
                        message: format!(
                            "malformed session.event during Session::run (the \
                             event could not be collected): {err}"
                        ),
                    });
                }
                None => {}
            }
            let root_idle = match notification.session_status() {
                Some(Ok(status)) => status.session_id == *root && status.status == "idle",
                Some(Err(err)) => {
                    // A malformed session.status could be the root idle
                    // notification — a silent skip would hang the run
                    // forever. Fail visibly.
                    tracing::warn!(
                        error = %err,
                        method = %notification.method,
                        payload = ?notification.payload,
                        "malformed session.status during Session::run; Python \
                         raises on malformed notifications, Rust fails with \
                         SdkProtocol"
                    );
                    return Err(Error::SdkProtocol {
                        message: format!(
                            "malformed session.status during Session::run (the \
                             root idle state could not be determined): {err}"
                        ),
                    });
                }
                None => false,
            };
            notifications.push(notification);
            if root_idle {
                break;
            }
            notification = subscription.recv().await?;
            // Same ordering as the receipt wait: the callback observes the
            // delivered notification before the lag gate can fail the run.
            if let Some(callback) = on_notification {
                callback(&notification);
            }
            ensure_no_lag(&mut subscription)?;
        }

        let finish_reason = extract_finish_reason(&events)?;
        let final_response = derive_final_response(&events);
        Ok(RunResult {
            session_id: self.session_id.clone(),
            final_response,
            finish_reason,
            events,
            notifications,
        })
    }

    /// Read this session's effective working directory — Python
    /// `Session.get_working_directory` parity.
    ///
    /// Upstream `session/working-directory/get`
    /// (`packages/sdk/server/src/server.ts` at `dsh-v0.2.1-rc.1`): an
    /// unknown session id creates the Session, a missing directory is
    /// recovered to its origin, and the validated absolute directory is
    /// returned. A response without a `cwd` string is [`Error::SdkProtocol`].
    pub async fn get_working_directory(&self) -> Result<String, Error> {
        self.harness
            .client
            .read()
            .await
            .get_working_directory(&self.session_id)
            .await
    }

    /// Change this session's working directory and return the validated
    /// absolute result — Python `Session.set_working_directory` parity.
    ///
    /// Upstream `session/working-directory/set`
    /// (`packages/sdk/server/src/server.ts` at `dsh-v0.2.1-rc.1`): a relative
    /// `path` resolves against the Session's current directory; the session
    /// origin and permissions are unchanged.
    pub async fn set_working_directory(&self, path: impl Into<String>) -> Result<String, Error> {
        self.harness
            .client
            .read()
            .await
            .set_working_directory(&self.session_id, path)
            .await
    }
}

/// Fail the run when the notification subscription has fallen behind the
/// broadcast capacity: dropped notifications are irrecoverable, and the
/// dropped set can include the inbox receipt or the root-idle notification,
/// so the run cannot be trusted (and might otherwise hang forever).
fn ensure_no_lag(subscription: &mut NotificationSubscription) -> Result<(), Error> {
    if subscription.take_lagged() {
        return Err(Error::SdkProtocol {
            message: format!(
                "the notification subscription fell behind the \
                 {DEFAULT_BROADCAST_CAPACITY}-notification broadcast buffer and \
                 dropped notifications; the inbox receipt or root-idle \
                 notification may have been lost, so this run's result cannot \
                 be trusted"
            ),
        });
    }
    Ok(())
}

/// A user turn for [`Session::run`], mirroring Python's `normalize_input`.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// Plain text; normalized to a single `text` content block.
    Text(String),
    /// Raw content blocks, sent verbatim.
    Blocks(Vec<ContentBlock>),
}

/// The result of one [`Session::run`], field-for-field the **Python** SDK's
/// `RunResult` (upstream `python/sdk/src/deepseek_harness/api.py:40-46`):
/// exactly the five Python fields of spec §6.2 — the v0.1 session-root
/// path field is dropped, with no replacement (spec §5). The TypeScript
/// SDK's `RunResult` lacks `finish_reason`; Rust intentionally follows
/// Python.
#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    /// The SDK session id this turn ran on.
    pub session_id: String,
    /// Text concatenation of the last usable root `assistant/message`
    /// event's text blocks: a string `text` contributes its value; `null`,
    /// a missing `text`, or any other non-string `text` contributes `""`.
    /// Python coerces a *truthy* non-string `text` through `str()` instead
    /// (`42` → `"42"`, `true` → `"True"`) — a recorded divergence, not
    /// parity (spec §7.6). The activity interval is scanned in reverse; a
    /// last `assistant/message` whose `data` is not an object or whose
    /// resolved `content` (`data.message.content` when `data.message` is an
    /// object, else `data.content`) is not an array is skipped and the scan
    /// falls back to the next earlier `assistant/message`. `""` when the
    /// interval contains no usable `assistant/message` (Python algorithm,
    /// `python/sdk/src/deepseek_harness/api.py:211-228`).
    pub final_response: String,
    /// The last root `turn/end` event's `data.reason.kind` inside the
    /// activity interval (`None` when the window has no `turn/end`; Python
    /// algorithm, `python/sdk/src/deepseek_harness/api.py:231-248`).
    pub finish_reason: Option<String>,
    /// Root-session `session.event` payloads only, in transport order.
    pub events: Vec<Value>,
    /// Every tree notification (root + discovered descendants, incl.
    /// `session.status` / `subagent.*`), in transport order.
    pub notifications: Vec<Notification>,
}

/// Extract the finish reason from a collected activity interval, Python
/// `finish_reason` verbatim: the **last** `turn/end` event's
/// `data.reason.kind` (reversed scan). No `turn/end` → `Ok(None)`. A
/// `turn/end` without a string `data.reason.kind` → [`Error::SdkProtocol`]
/// with the exact message `turn/end event requires a string data.reason.kind`.
///
/// Malformedness is checked only on the last `turn/end` — the reversed scan
/// stops there, so earlier events are never reached.
pub fn extract_finish_reason(events: &[Value]) -> Result<Option<String>, Error> {
    for event in events.iter().rev() {
        if event.get("type").and_then(Value::as_str) != Some("turn/end") {
            continue;
        }
        return match event.pointer("/data/reason/kind").and_then(Value::as_str) {
            Some(kind) => Ok(Some(kind.to_owned())),
            None => Err(Error::SdkProtocol {
                message: "turn/end event requires a string data.reason.kind".into(),
            }),
        };
    }
    Ok(None)
}

/// Python `final_response`, except the recorded §7.6 divergence: a reversed
/// scan for the last root `assistant/message` whose `data` is an object and
/// whose resolved `content` is an array. Content lives at `data.message.content`
/// when `data.message` is an object, else at `data.content` (Python
/// `isinstance` walk). A last `assistant/message` whose `data` is not an
/// object, or whose resolved `content` is not an array, is malformed and
/// skipped (`continue` inside the reversed loop), so the scan **falls back to
/// the next earlier `assistant/message`** (Python `api.py:211-228`). `""` when
/// no usable `assistant/message` exists. Blocks with `type == "text"`
/// contribute their string `text`; `text: null`, a missing `text`, or any
/// other non-string `text` contributes `""`. Python coerces a *truthy*
/// non-string `text` through `str()` instead: the reversed scan and its
/// two fallbacks are parity, this one block-level rule is a recorded
/// divergence (spec §7.6).
fn derive_final_response(events: &[Value]) -> String {
    for event in events.iter().rev() {
        if event.get("type").and_then(Value::as_str) != Some("assistant/message") {
            continue;
        }
        // Python fallback #1: `data` is not a dict.
        let Some(data) = event.get("data").and_then(Value::as_object) else {
            continue;
        };
        // Content lives at `data.message.content` when `data.message` is an
        // object, else at `data.content` (Python `isinstance` walk).
        let content_owner = match data.get("message") {
            Some(message) if message.is_object() => message.as_object(),
            _ => Some(data),
        };
        // Python fallback #2: resolved `content` is not a list.
        let Some(blocks) = content_owner
            .and_then(|owner| owner.get("content"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        return blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            // A non-string `text` (including `null` and a missing key)
            // contributes "". Python's `str(block.get("text") or "")` coerces
            // a *truthy* non-string instead — the recorded divergence, spec
            // §7.6; do not "fix" this back without a superseding decision.
            .map(|block| block.get("text").and_then(Value::as_str).unwrap_or(""))
            .collect();
    }
    String::new()
}

/// Python `_is_inbox_receipt` verbatim: an `agent/inbox/spliced` event whose
/// `data.inserted` list contains an object with `id` == `message_id` (the
/// field is `id`, **not** `messageId`; defensive pointer walk).
fn is_inbox_receipt(event: &Value, message_id: &str) -> bool {
    if event.get("type").and_then(Value::as_str) != Some("agent/inbox/spliced") {
        return false;
    }
    let Some(inserted) = event.pointer("/data/inserted").and_then(Value::as_array) else {
        return false;
    };
    inserted
        .iter()
        .any(|item| item.get("id").and_then(Value::as_str) == Some(message_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn turn_end_with_kind(kind: &str) -> Value {
        json!({"type": "turn/end", "data": {"reason": {"kind": kind}}})
    }

    fn malformed_turn_end() -> Value {
        json!({"type": "turn/end", "data": {"reason": {}}})
    }

    fn unrelated_event() -> Value {
        json!({"type": "assistant/message", "data": {"content": []}})
    }

    /// Compile-time spec §6.2 assertion: `RunResult` has exactly the five
    /// Python fields. Both the construction and the exhaustive destructure
    /// name every field — no `..`, no `_` — so a field added (including a
    /// resurrection of the v0.1 session-root path), renamed, or removed
    /// fails the build. This guards the field set only; it does not prove
    /// the absence of an accessor method.
    #[test]
    fn run_result_has_exactly_the_five_python_fields() {
        let result = RunResult {
            session_id: "session-1".to_string(),
            final_response: "hello".to_string(),
            finish_reason: Some("completed".to_string()),
            events: vec![],
            notifications: vec![],
        };
        let RunResult {
            session_id,
            final_response,
            finish_reason,
            events,
            notifications,
        } = result;
        assert_eq!(session_id, "session-1");
        assert_eq!(final_response, "hello");
        assert_eq!(finish_reason.as_deref(), Some("completed"));
        assert!(events.is_empty());
        assert!(notifications.is_empty());
    }

    #[test]
    fn extract_finish_reason_present_kind_returns_some() {
        let events = vec![unrelated_event(), turn_end_with_kind("completed")];
        assert_eq!(
            extract_finish_reason(&events).unwrap(),
            Some("completed".to_string())
        );
    }

    #[test]
    fn extract_finish_reason_without_turn_end_returns_none() {
        let events = vec![unrelated_event()];
        assert_eq!(extract_finish_reason(&events).unwrap(), None);
    }

    #[test]
    fn extract_finish_reason_malformed_turn_end_is_sdk_protocol() {
        let events = vec![malformed_turn_end()];
        let err = extract_finish_reason(&events).unwrap_err();
        match err {
            Error::SdkProtocol { message } => {
                assert_eq!(message, "turn/end event requires a string data.reason.kind");
            }
            other => panic!("expected SdkProtocol, got {other:?}"),
        }
    }

    #[test]
    fn extract_finish_reason_picks_the_last_turn_end() {
        // The last turn/end wins; malformedness is checked only on it.
        let events = vec![turn_end_with_kind("completed"), malformed_turn_end()];
        assert!(matches!(
            extract_finish_reason(&events),
            Err(Error::SdkProtocol { .. })
        ));

        // A valid last turn/end hides an earlier malformed one — the
        // reversed scan stops at the last and never reaches earlier events.
        let events = vec![malformed_turn_end(), turn_end_with_kind("max-tokens")];
        assert_eq!(
            extract_finish_reason(&events).unwrap(),
            Some("max-tokens".to_string())
        );
    }

    // Cross-implementation parity with upstream Python `final_response`
    // (`python/sdk/src/deepseek_harness/api.py:211-228` @ c389f96bf3) **on
    // the shared domain**: for a string (or absent/`null`) `text` the case
    // table below is the Python source's output byte for byte. A *truthy*
    // non-string `text` (`42` → "42", `true` → "True", `[1]` → "[1]",
    // `{"a": 1}` → "{'a': 1}") is the one recorded divergence — Python
    // coerces it through `str()`, the crate contributes `""` (spec §7.6;
    // the two rows are marked inline). The discriminating cases ("falls back
    // when last content/data is null") guard against the bug: a malformed
    // last `assistant/message` must fall back to an earlier one.
    #[test]
    fn derive_final_response_matches_python_on_parity_edge_cases() {
        fn am(content: Value) -> Value {
            json!({"type": "assistant/message", "data": {"message": {"content": content}}})
        }
        fn am_data(data: Value) -> Value {
            json!({"type": "assistant/message", "data": data})
        }
        let cases: &[(&str, Vec<Value>, &str)] = &[
            ("empty interval", vec![], ""),
            (
                "single message",
                vec![am(json!([{"type": "text", "text": "hi"}]))],
                "hi",
            ),
            (
                "last usable message wins",
                vec![
                    am(json!([{"type": "text", "text": "old"}])),
                    am(json!([{"type": "text", "text": "new"}])),
                ],
                "new",
            ),
            (
                "falls back when last content is null",
                vec![
                    am(json!([{"type": "text", "text": "earlier"}])),
                    am(serde_json::Value::Null),
                ],
                "earlier",
            ),
            (
                "falls back when last data is null",
                vec![
                    am(json!([{"type": "text", "text": "earlier"}])),
                    am_data(serde_json::Value::Null),
                ],
                "earlier",
            ),
            (
                "falls back when last content is a scalar",
                vec![
                    am(json!([{"type": "text", "text": "earlier"}])),
                    am(json!("not-an-array")),
                ],
                "earlier",
            ),
            (
                "all malformed yields empty",
                vec![
                    am(serde_json::Value::Null),
                    am_data(serde_json::Value::Null),
                ],
                "",
            ),
            (
                "isinstance walk: flat data.content",
                vec![am_data(
                    json!({"content": [{"type": "text", "text": "flat"}]}),
                )],
                "flat",
            ),
            (
                "null text contributes empty",
                vec![am(json!([{"type": "text", "text": null}]))],
                "",
            ),
            ("empty content list yields empty", vec![am(json!([]))], ""),
            (
                "non-object blocks skipped",
                vec![am(json!(["str", 42, {"type": "text", "text": "ok"}, null]))],
                "ok",
            ),
            // Recorded divergence (spec §7.6): Python's
            // `str(block.get("text") or "")` coerces a *truthy* non-string
            // — `42` → "42", `true` → "True", `[1]` → "[1]", `{"a": 1}` →
            // "{'a': 1}". The crate contributes "" for every non-string
            // `text`, which the two rows below assert (number and object;
            // a truthy non-string flips every one of them together).
            (
                "divergence: truthy non-string text (number) yields empty",
                vec![am(json!([{"type": "text", "text": 42}]))],
                "",
            ),
            (
                "divergence: truthy non-string text (object) yields empty",
                vec![am(json!([{"type": "text", "text": {"a": 1}}]))],
                "",
            ),
            // Python's `isinstance(data.get("message"), dict)` is false for a
            // non-object `message`, so content resolves at `data.content`.
            (
                "message present but not an object: data.content is used",
                vec![am_data(json!({
                    "message": "not-an-object",
                    "content": [{"type": "text", "text": "flat"}],
                }))],
                "flat",
            ),
            // Python fallback #1 with a non-object `data` that is not `null`.
            (
                "non-object data (not null) is skipped",
                vec![am_data(json!([]))],
                "",
            ),
        ];
        for (id, events, expected) in cases {
            assert_eq!(
                derive_final_response(events),
                *expected,
                "{id}: Rust `derive_final_response` must match upstream Python \
                 `final_response` byte-for-byte on the shared domain \
                 (python/sdk/src/deepseek_harness/api.py:211-228 @ c389f96bf3); \
                 the `divergence:` rows assert the crate's recorded rule instead \
                 (spec §7.6)"
            );
        }
    }
}
