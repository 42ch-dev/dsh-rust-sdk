//! Attach to a DSH **web application** that is already running.
//!
//! The stdio [`crate::DeepSeekHarness`] owns a headless `sdk`-profile runtime.
//! The web harness is a different process and profile, and its sessions are
//! served by the web application's authenticated Remote API. This module is
//! the attach adapter described by the architecture spec: it exchanges the
//! web launch token for an API cookie, opens the `/api/remote.mux` WebSocket,
//! and exposes the web Session reads (`session/list` and `session/follow`) as
//! ordinary Rust calls.
//!
//! A background task owns the WebSocket and continuously reads it, answering
//! the Gateway's Ping heartbeat without requiring the caller to poll a stream.
//! Logical follow streams are multiplexed over that socket and may be read
//! concurrently with unary HTTP calls and with one another.
//!
//! Only plain loopback HTTP is supported. The web listener's TLS mode is
//! deliberately not accepted here: a TLS listener needs a certificate policy
//! and a TLS stack that this optional adapter does not ship.
//!
//! The adapter is behind the `attach` Cargo feature so the normal SDK build
//! remains a stdio client with no web transport dependencies.

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::header::{LOCATION, SET_COOKIE};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

/// Configuration for attaching to a running DSH web application.
///
/// Construct it with [`AttachConfig::new`] and optionally bound each network
/// operation with [`AttachConfig::with_request_timeout`]. The launch token is
/// redacted by the `Debug` implementation.
#[derive(Clone)]
#[non_exhaustive]
pub struct AttachConfig {
    /// The loopback origin printed by the web harness, e.g.
    /// `http://127.0.0.1:3080/`. The launch token is not part of this value.
    pub base_url: String,
    /// The live launch token from the printed `?token=...` URL.
    pub token: String,
    /// Optional bound for the `/connect` exchange, the WebSocket handshake,
    /// each unary Remote call, and a graceful `close`. Opening a follow stream
    /// is not bounded. `None` uses no bound for the network operations,
    /// matching the stdio client's default; `close` then falls back to a
    /// five-second bound.
    pub request_timeout: Option<Duration>,
}

impl AttachConfig {
    /// Create a configuration for a loopback web harness origin and launch token.
    #[must_use]
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            token: token.into(),
            request_timeout: None,
        }
    }

    /// Bound the `/connect` exchange, WebSocket handshake, unary calls, and
    /// graceful close by `timeout` (not opening or reading a follow stream).
    #[must_use]
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = Some(timeout);
        self
    }
}

impl fmt::Debug for AttachConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AttachConfig")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .field("request_timeout", &self.request_timeout)
            .finish_non_exhaustive()
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Maximum number of frames buffered for one follow stream before its
/// consumer is considered lagging.
const STREAM_BUFFER_CAPACITY: usize = 256;

/// Bound for the best-effort Close frame write performed by the mux task.
const CLOSE_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Errors raised while attaching to or reading from a running DSH web app.
///
/// Transport variants retain the underlying error as [`std::error::Error::source`]
/// where one exists. Request URLs are stripped before an error is stored or
/// formatted so the `/connect` launch token cannot leak through a transport
/// failure. A timed-out operation has its own [`AttachError::Timeout`] variant.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    /// The attach configuration is not a supported loopback target.
    #[error("invalid attach configuration: {0}")]
    Config(String),
    /// The launch token was refused or the `/connect` exchange failed.
    #[error("attach authentication failed: {0}")]
    Auth(String),
    /// An HTTP transport or non-success response failed.
    #[error("attach HTTP failure: {message}")]
    Http {
        /// The operation and failure, without the request URL.
        message: String,
        /// The underlying transport or decode error, when there is one.
        #[source]
        source: Option<BoxError>,
    },
    /// The WebSocket transport failed, closed unexpectedly, or could not be
    /// established.
    #[error("attach WebSocket failure: {message}")]
    WebSocket {
        /// The operation and failure.
        message: String,
        /// The underlying WebSocket error, when there is one.
        #[source]
        source: Option<BoxError>,
    },
    /// An attach operation exceeded its configured `request_timeout`.
    #[error("attach operation timed out: {operation}")]
    Timeout {
        /// The operation that did not finish in time.
        operation: String,
        /// The underlying timeout error, when there is one.
        #[source]
        source: Option<BoxError>,
    },
    /// A follow stream fell behind its bounded per-stream frame buffer. The
    /// stream was cancelled so the shared mux heartbeat and other streams stay
    /// responsive.
    #[error("attach follow stream fell behind its bounded buffer of {capacity} frames")]
    StreamLagged {
        /// Maximum number of frames buffered for one follow stream.
        capacity: usize,
    },
    /// The client was closed, either by [`AttachClient::close`] or because its
    /// owner dropped it.
    #[error("attach client is closed")]
    Closed,
    /// The server's response did not match the Remote protocol.
    #[error("attach protocol error: {0}")]
    Protocol(String),
    /// The server returned a typed Remote failure.
    #[error("attach remote error {code}: {message}")]
    Remote {
        /// The stable Remote error code.
        code: String,
        /// The server's message.
        message: String,
        /// The server's structured details, when present.
        details: Value,
    },
    /// A response or request body was not valid JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// An underlying I/O operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl AttachError {
    fn http(operation: impl Into<String>, error: reqwest::Error) -> Self {
        let operation = operation.into();
        let timed_out = error.is_timeout();
        let error = error.without_url();
        let message = format!("{operation}: {error}");
        let source: BoxError = Box::new(error);
        if timed_out {
            Self::Timeout {
                operation,
                source: Some(source),
            }
        } else {
            Self::Http {
                message,
                source: Some(source),
            }
        }
    }

    fn websocket(
        operation: impl Into<String>,
        error: tokio_tungstenite::tungstenite::Error,
    ) -> Self {
        Self::WebSocket {
            message: format!("{}: {error}", operation.into()),
            source: Some(Box::new(error)),
        }
    }
}

/// One row of the web application's `session/list` response.
#[non_exhaustive]
#[derive(Debug, Clone, Deserialize)]
pub struct SessionSummary {
    /// The session id.
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// Last activity time in milliseconds since the Unix epoch.
    #[serde(rename = "updatedAt", default)]
    pub updated_at: u64,
    /// Whether a live Agent currently owns the session.
    #[serde(default)]
    pub running: bool,
    /// Whether the session has no turn yet.
    #[serde(default)]
    pub blank: bool,
    /// The session's workspace directory, when known.
    #[serde(default)]
    pub cwd: Option<String>,
    /// The direct parent of a subagent session.
    #[serde(rename = "parentSessionId", default)]
    pub parent_session_id: Option<String>,
    /// The session origin, e.g. `subagent`, when recorded.
    #[serde(default)]
    pub origin: Option<String>,
    /// Whether the Host currently has an Agent for this session.
    #[serde(rename = "agentAvailable", default)]
    pub agent_available: bool,
    /// Persistence format status, when the Host reports one.
    #[serde(rename = "formatStatus", default)]
    pub format_status: Option<String>,
    /// The summary projection block, when the Host supplies one.
    #[serde(default)]
    pub projections: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct SessionListValue {
    items: Vec<SessionSummary>,
}

/// Options for one `session/follow` stream.
///
/// Start from [`FollowOptions::default`] and adjust with the builder methods.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FollowOptions {
    /// Ask for the Web UI's process-local assistant streaming frames. On by
    /// default so an attached UI can see changes at token granularity rather
    /// than only at durable message boundaries.
    pub assistant_stream: bool,
    /// Limit the opening snapshot to this many messages. `None` uses the
    /// server's default history window.
    pub max_messages: Option<u32>,
}

impl Default for FollowOptions {
    fn default() -> Self {
        Self {
            assistant_stream: true,
            max_messages: None,
        }
    }
}

impl FollowOptions {
    /// Request (or omit) process-local assistant streaming frames.
    #[must_use]
    pub fn with_assistant_stream(mut self, assistant_stream: bool) -> Self {
        self.assistant_stream = assistant_stream;
        self
    }

    /// Limit the opening snapshot to `max_messages` messages.
    #[must_use]
    pub fn with_max_messages(mut self, max_messages: u32) -> Self {
        self.max_messages = Some(max_messages);
        self
    }
}

type StreamSender = mpsc::Sender<StreamEvent>;

enum StreamEvent {
    Item(Value),
    End,
    Error(AttachError),
}

struct StreamSlot {
    sender: StreamSender,
    lagged: Arc<AtomicBool>,
}

#[derive(Clone)]
enum Terminal {
    ClientClosed,
    WebSocket(String),
    Protocol(String),
}

struct MuxState {
    streams: HashMap<String, Arc<StreamSlot>>,
    terminal: Option<Terminal>,
}

enum MuxCommand {
    Send {
        text: String,
        ack: Option<oneshot::Sender<Result<(), AttachError>>>,
    },
    Close,
    Shutdown,
}

struct AttachShared {
    commands: mpsc::UnboundedSender<MuxCommand>,
    state: StdMutex<MuxState>,
}

impl AttachShared {
    fn lock(&self) -> MutexGuard<'_, MuxState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn terminal_error(&self) -> AttachError {
        match self.lock().terminal.clone() {
            Some(terminal) => terminal_into_error(terminal),
            None => AttachError::WebSocket {
                message: "the Remote WebSocket is not available".to_string(),
                source: None,
            },
        }
    }

    fn terminal_error_if_closed(&self) -> Option<AttachError> {
        self.lock().terminal.clone().map(terminal_into_error)
    }

    fn remove_stream(&self, stream_id: &str) {
        self.lock().streams.remove(stream_id);
    }

    async fn send_text(&self, text: String) -> Result<(), AttachError> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.commands
            .send(MuxCommand::Send {
                text,
                ack: Some(ack_tx),
            })
            .map_err(|_| self.terminal_error())?;
        match ack_rx.await {
            Ok(result) => result,
            Err(_) => Err(self.terminal_error()),
        }
    }

    fn send_text_nowait(&self, text: String) {
        let _ = self.commands.send(MuxCommand::Send { text, ack: None });
    }
}

fn finish_mux(shared: &AttachShared, terminal: Terminal) {
    let mut state = shared.lock();
    if state.terminal.is_none() {
        state.terminal = Some(terminal);
    }
    // Dropping every stream sender wakes each FollowHandle with an error that
    // names the terminal condition recorded above.
    state.streams.clear();
}

fn mark_client_closed(shared: &AttachShared) {
    let mut state = shared.lock();
    state.terminal = Some(Terminal::ClientClosed);
    state.streams.clear();
}

fn terminal_into_error(terminal: Terminal) -> AttachError {
    match terminal {
        Terminal::ClientClosed => AttachError::Closed,
        Terminal::WebSocket(message) => AttachError::WebSocket {
            message,
            source: None,
        },
        Terminal::Protocol(message) => AttachError::Protocol(message),
    }
}

/// A connected web attach client. It owns one authenticated API WebSocket for
/// as long as it lives, plus the background task that reads it and answers
/// keepalive pings. Dropping the client sends a best-effort WebSocket Close
/// and ends the API Peer.
pub struct AttachClient {
    base_url: Url,
    cookie: String,
    http: reqwest::Client,
    request_timeout: Option<Duration>,
    shared: Arc<AttachShared>,
    task: Option<JoinHandle<()>>,
}

impl fmt::Debug for AttachClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AttachClient")
            .field("base_url", &self.base_url)
            .field("cookie", &"<redacted>")
            .field("request_timeout", &self.request_timeout)
            .finish_non_exhaustive()
    }
}

impl Drop for AttachClient {
    fn drop(&mut self) {
        // Drop cannot await, so ask the background task to close the socket.
        let _ = self.shared.commands.send(MuxCommand::Shutdown);
    }
}

impl AttachClient {
    /// Exchange the web launch token for an API cookie and establish the
    /// authenticated `/api/remote.mux` WebSocket.
    ///
    /// The token is a live credential: it is carried only in the `/connect`
    /// request, never logged by this module, and this client never writes it
    /// to disk. Only a plain loopback `http://` origin is accepted. The
    /// resolved Mux `Location` must remain on that same loopback host and port,
    /// and the HTTP client never consults environment or system proxies.
    ///
    /// A background task starts reading the socket before this method returns:
    /// it answers gateway `Ping` frames with `Pong` even while the caller is
    /// idle, and routes logical stream frames to their [`FollowHandle`]s.
    ///
    /// # Errors
    ///
    /// Returns [`AttachError::Config`] for an invalid origin, an empty token,
    /// or a Mux `Location` that leaves the loopback origin;
    /// [`AttachError::Auth`] when the token exchange is refused or yields no
    /// API cookie; [`AttachError::Timeout`] when a configured
    /// `request_timeout` expires during the exchange or handshake; and
    /// [`AttachError::Http`] or [`AttachError::WebSocket`] for transport
    /// failures. Transport errors never include the `/connect` request URL.
    pub async fn connect(config: AttachConfig) -> Result<Self, AttachError> {
        let mut base = Url::parse(config.base_url.trim())
            .map_err(|error| AttachError::Config(format!("invalid base URL: {error}")))?;
        if base.scheme() != "http" {
            return Err(AttachError::Config(
                "attach supports a loopback http:// web harness only; https:// is not supported"
                    .to_string(),
            ));
        }
        if !is_loopback_host(&base) {
            return Err(AttachError::Config(
                "attach refuses a non-loopback web harness address".to_string(),
            ));
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err(AttachError::Config(
                "attach refuses a base URL containing userinfo".to_string(),
            ));
        }
        let token = config.token.trim();
        if token.is_empty() {
            return Err(AttachError::Config(
                "the launch token must not be empty".to_string(),
            ));
        }
        base.set_query(None);
        base.set_fragment(None);
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }

        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            // Loopback only: never let an environment/system proxy see the
            // launch-token query or the minted API cookie.
            .no_proxy()
            .build()
            .map_err(|error| AttachError::Http {
                message: format!("building the HTTP client: {error}"),
                source: Some(Box::new(error)),
            })?;
        let mut connect = base
            .join("connect")
            .map_err(|error| AttachError::Config(format!("cannot resolve /connect: {error}")))?;
        connect
            .query_pairs_mut()
            .append_pair("token", token)
            .append_pair("interactions", "none");
        let mut request = http.get(connect);
        if let Some(timeout) = config.request_timeout {
            request = request.timeout(timeout);
        }
        let response = request
            .send()
            .await
            .map_err(|error| AttachError::http("/connect", error))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(AttachError::Auth(
                "the web harness refused the launch token".to_string(),
            ));
        }
        if !status.is_redirection() {
            return Err(AttachError::Auth(format!(
                "the web harness answered /connect with HTTP {}",
                status.as_u16()
            )));
        }
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| AttachError::Auth("/connect returned no Mux location".to_string()))?;
        let cookie = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .map(str::trim)
            .filter(|pair| !pair.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        if cookie.is_empty() {
            return Err(AttachError::Auth(
                "/connect returned no API cookie".to_string(),
            ));
        }

        let ws = resolve_mux_url(&base, location)?;
        let origin = base.origin().ascii_serialization();
        let mut request = ws
            .as_str()
            .into_client_request()
            .map_err(|error| AttachError::websocket("building the WebSocket request", error))?;
        request.headers_mut().insert(
            "cookie",
            tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&cookie)
                .map_err(|error| AttachError::Auth(error.to_string()))?,
        );
        request.headers_mut().insert(
            "origin",
            tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&origin)
                .map_err(|error| AttachError::Config(error.to_string()))?,
        );
        let socket = match config.request_timeout {
            Some(timeout) => match tokio::time::timeout(timeout, connect_async(request)).await {
                Ok(result) => {
                    result
                        .map_err(|error| AttachError::websocket("WebSocket handshake", error))?
                        .0
                }
                Err(_elapsed) => {
                    return Err(AttachError::Timeout {
                        operation: "WebSocket handshake".to_string(),
                        source: None,
                    })
                }
            },
            None => {
                connect_async(request)
                    .await
                    .map_err(|error| AttachError::websocket("WebSocket handshake", error))?
                    .0
            }
        };

        let (commands, commands_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(AttachShared {
            commands,
            state: StdMutex::new(MuxState {
                streams: HashMap::new(),
                terminal: None,
            }),
        });
        let task = tokio::spawn(mux_task(socket, commands_rx, Arc::clone(&shared)));

        Ok(Self {
            base_url: base,
            cookie,
            http,
            request_timeout: config.request_timeout,
            shared,
            task: Some(task),
        })
    }

    /// Read the web application's visible Session rows.
    ///
    /// # Errors
    ///
    /// Returns [`AttachError::Closed`] after [`AttachClient::close`] or client
    /// shutdown, [`AttachError::WebSocket`] when the WebSocket has ended
    /// unexpectedly, [`AttachError::Auth`] when the API cookie is rejected
    /// (HTTP 401), [`AttachError::Http`] or [`AttachError::Timeout`] for a
    /// failed or timed-out request, [`AttachError::Remote`] for a typed Remote
    /// failure, [`AttachError::Protocol`] for a response envelope that does
    /// not match the Remote protocol, and [`AttachError::Json`] when the list
    /// result cannot be decoded.
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, AttachError> {
        let value = self.call("session/list", list_sessions_payload()).await?;
        let list: SessionListValue = serde_json::from_value(value)?;
        Ok(list.items)
    }

    /// Follow one Session's durable log and, by default, its live assistant
    /// streaming frames. The first yielded frame is normally the opening
    /// `snapshot` carrying the session history.
    ///
    /// Follow handles multiplex over the client's single WebSocket without
    /// borrowing the client, so callers may keep several follows open while
    /// still calling [`AttachClient::list_sessions`] or opening more follows.
    /// Dropping a handle asks the server to cancel its stream.
    ///
    /// # Errors
    ///
    /// Returns [`AttachError::Closed`] if the client was closed or shut down
    /// before the stream could be opened, [`AttachError::WebSocket`] or
    /// [`AttachError::Protocol`] if the client or its WebSocket has already
    /// ended or fails while queueing the `open` frame, or
    /// [`AttachError::Json`] if the `open` frame cannot be encoded.
    ///
    /// Opening a follow stream is not bounded by
    /// [`AttachConfig::request_timeout`].
    pub async fn follow_session(
        &self,
        session_id: &str,
        options: FollowOptions,
    ) -> Result<FollowHandle, AttachError> {
        if let Some(error) = self.shared.terminal_error_if_closed() {
            return Err(error);
        }
        let stream_id = Uuid::new_v4().simple().to_string();
        let (events_tx, events_rx) = mpsc::channel(STREAM_BUFFER_CAPACITY);
        let lagged = Arc::new(AtomicBool::new(false));
        let slot = Arc::new(StreamSlot {
            sender: events_tx,
            lagged: Arc::clone(&lagged),
        });
        {
            let mut state = self.shared.lock();
            if let Some(terminal) = state.terminal.clone() {
                return Err(terminal_into_error(terminal));
            }
            state.streams.insert(stream_id.clone(), Arc::clone(&slot));
        }
        let frame = follow_open_frame(&stream_id, follow_request(session_id, &options));
        let text = serde_json::to_string(&frame)?;
        if let Err(error) = self.shared.send_text(text).await {
            self.shared.remove_stream(&stream_id);
            return Err(error);
        }
        Ok(FollowHandle {
            stream_id,
            events: events_rx,
            lagged,
            shared: Arc::clone(&self.shared),
            ended: false,
            cancelled: false,
        })
    }

    /// Send a WebSocket Close frame and wait for the background task to stop.
    ///
    /// After it returns the client is closed and further calls return
    /// [`AttachError::Closed`]. The wait is bounded by `request_timeout` when
    /// configured, otherwise by five seconds; a timeout aborts the task and
    /// returns [`AttachError::Timeout`]. Calling `close` on a closed client is
    /// a no-op.
    ///
    /// # Errors
    ///
    /// Returns [`AttachError::Timeout`] if the background task does not stop
    /// within its bound, or [`AttachError::WebSocket`] if the task terminated
    /// abnormally.
    pub async fn close(&mut self) -> Result<(), AttachError> {
        let Some(mut task) = self.task.take() else {
            return Ok(());
        };
        let _ = self.shared.commands.send(MuxCommand::Close);
        let wait = self
            .request_timeout
            .unwrap_or_else(|| Duration::from_secs(5));
        let result = match tokio::time::timeout(wait, &mut task).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => {
                if error.is_cancelled() {
                    Ok(())
                } else {
                    Err(AttachError::WebSocket {
                        message: format!("the attach background task failed: {error}"),
                        source: None,
                    })
                }
            }
            Err(_elapsed) => {
                task.abort();
                Err(AttachError::Timeout {
                    operation: "closing the Remote WebSocket".to_string(),
                    source: None,
                })
            }
        };
        mark_client_closed(&self.shared);
        result
    }

    async fn call(&self, endpoint: &str, payload: Value) -> Result<Value, AttachError> {
        if let Some(error) = self.shared.terminal_error_if_closed() {
            return Err(error);
        }
        let rpc_id = Uuid::new_v4().to_string();
        let url = self
            .base_url
            .join(&format!("api/{endpoint}"))
            .map_err(|error| AttachError::Config(format!("cannot resolve {endpoint}: {error}")))?;
        let envelope = json!({
            "type": "client-request",
            "rpcId": rpc_id,
            "method": endpoint,
            "payload": payload
        });
        let mut request = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .header("cookie", &self.cookie)
            .body(serde_json::to_vec(&envelope)?);
        if let Some(timeout) = self.request_timeout {
            request = request.timeout(timeout);
        }
        let response = request
            .send()
            .await
            .map_err(|error| AttachError::http(endpoint, error))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(AttachError::Auth(format!(
                "{endpoint} rejected the API cookie"
            )));
        }
        if !status.is_success() {
            return Err(AttachError::Http {
                message: format!("{endpoint} answered HTTP {}", status.as_u16()),
                source: None,
            });
        }
        let value: Value = response
            .json()
            .await
            .map_err(|error| AttachError::http(format!("{endpoint} response"), error))?;
        parse_rpc_response(value, &rpc_id)
    }
}

/// One active `session/follow` stream, multiplexed over its client's single
/// WebSocket. Dropping the handle asks the server to cancel the logical
/// stream; [`FollowHandle::cancel`] does the same while reporting a failure to
/// queue the cancel frame.
pub struct FollowHandle {
    stream_id: String,
    events: mpsc::Receiver<StreamEvent>,
    lagged: Arc<AtomicBool>,
    shared: Arc<AttachShared>,
    ended: bool,
    cancelled: bool,
}

impl fmt::Debug for FollowHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FollowHandle")
            .field("stream_id", &self.stream_id)
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

impl FollowHandle {
    /// Read the next frame from this follow stream. `Ok(None)` means the
    /// server ended the stream cleanly; after it, `next` keeps returning
    /// `Ok(None)`.
    ///
    /// # Errors
    ///
    /// Returns [`AttachError::Remote`] when the server sent a stream error,
    /// [`AttachError::Protocol`] for a stream error frame with no error
    /// object, or [`AttachError::Closed`] / [`AttachError::WebSocket`] when
    /// the owning client was closed or its socket ended before a clean `end`.
    /// Returns [`AttachError::StreamLagged`] when this handle's bounded frame
    /// buffer filled because it was not polled fast enough; that stream is
    /// cancelled while the client and other streams remain usable.
    pub async fn next(&mut self) -> Result<Option<Value>, AttachError> {
        if self.ended {
            return Ok(None);
        }
        if self.lagged.load(Ordering::Acquire) {
            self.ended = true;
            return Err(AttachError::StreamLagged {
                capacity: STREAM_BUFFER_CAPACITY,
            });
        }
        match self.events.recv().await {
            Some(event) => {
                if self.lagged.load(Ordering::Acquire) {
                    self.ended = true;
                    return Err(AttachError::StreamLagged {
                        capacity: STREAM_BUFFER_CAPACITY,
                    });
                }
                match event {
                    StreamEvent::Item(value) => Ok(Some(value)),
                    StreamEvent::End => {
                        self.ended = true;
                        Ok(None)
                    }
                    StreamEvent::Error(error) => {
                        self.ended = true;
                        Err(error)
                    }
                }
            }
            None => {
                self.ended = true;
                if self.lagged.load(Ordering::Acquire) {
                    return Err(AttachError::StreamLagged {
                        capacity: STREAM_BUFFER_CAPACITY,
                    });
                }
                Err(self.shared.terminal_error())
            }
        }
    }

    /// Ask the server to cancel this stream without closing the WebSocket.
    /// Consumes the handle so it cannot be read after cancellation. Calling it
    /// after the stream already ended cleanly, or after it was cancelled for
    /// lagging, is a no-op.
    ///
    /// # Errors
    ///
    /// Returns [`AttachError::Closed`] / [`AttachError::WebSocket`] if the
    /// owning client's socket is no longer available to send the cancel frame,
    /// or a serialization error if the frame cannot be encoded.
    pub async fn cancel(mut self) -> Result<(), AttachError> {
        if self.ended || self.lagged.load(Ordering::Acquire) {
            return Ok(());
        }
        self.cancelled = true;
        self.shared.remove_stream(&self.stream_id);
        let frame = json!({ "type": "cancel", "streamId": self.stream_id });
        let text = serde_json::to_string(&frame)?;
        self.shared.send_text(text).await
    }
}

impl Drop for FollowHandle {
    fn drop(&mut self) {
        self.shared.remove_stream(&self.stream_id);
        if self.cancelled || self.ended || self.lagged.load(Ordering::Acquire) {
            return;
        }
        let frame = json!({ "type": "cancel", "streamId": self.stream_id });
        if let Ok(text) = serde_json::to_string(&frame) {
            self.shared.send_text_nowait(text);
        }
    }
}

/// The background owner of the authenticated WebSocket. It continuously reads
/// frames (answering pings), serializes outbound frames, and fans logical
/// stream frames out to the matching [`FollowHandle`].
async fn mux_task(
    mut socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    mut commands: mpsc::UnboundedReceiver<MuxCommand>,
    shared: Arc<AttachShared>,
) {
    loop {
        tokio::select! {
            incoming = socket.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Err(terminal) = dispatch_stream_text(text.as_str(), &shared) {
                            finish_mux(&shared, terminal);
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if let Err(error) = socket.send(Message::Pong(payload)).await {
                            let message = format!("answering a gateway Ping failed: {error}");
                            finish_mux(&shared, Terminal::WebSocket(message));
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) => {
                        finish_mux(&shared, Terminal::WebSocket(
                            "the Remote WebSocket was closed by the server".to_string(),
                        ));
                        break;
                    }
                    Some(Ok(Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {}
                    Some(Err(error)) => {
                        finish_mux(&shared, Terminal::WebSocket(
                            format!("reading the Remote WebSocket failed: {error}"),
                        ));
                        break;
                    }
                    None => {
                        finish_mux(&shared, Terminal::WebSocket(
                            "the Remote WebSocket closed".to_string(),
                        ));
                        break;
                    }
                }
            }
            command = commands.recv() => {
                match command {
                    Some(MuxCommand::Send { text, ack }) => {
                        if let Err(error) = socket.send(Message::Text(text.into())).await {
                            let message = format!("sending a Remote frame failed: {error}");
                            if let Some(ack) = ack {
                                let _ = ack.send(Err(AttachError::WebSocket {
                                    message: message.clone(),
                                    source: Some(Box::new(error)),
                                }));
                            }
                            finish_mux(&shared, Terminal::WebSocket(message));
                            break;
                        }
                        if let Some(ack) = ack {
                            let _ = ack.send(Ok(()));
                        }
                    }
                    Some(MuxCommand::Close | MuxCommand::Shutdown) => {
                        close_mux_socket(&mut socket).await;
                        finish_mux(&shared, Terminal::ClientClosed);
                        break;
                    }
                    None => {
                        close_mux_socket(&mut socket).await;
                        finish_mux(&shared, Terminal::ClientClosed);
                        break;
                    }
                }
            }
        }
    }
}

async fn close_mux_socket(socket: &mut WebSocketStream<MaybeTlsStream<TcpStream>>) {
    let close = async {
        let _ = socket.send(Message::Close(None)).await;
        let _ = socket.flush().await;
    };
    let _ = tokio::time::timeout(CLOSE_WRITE_TIMEOUT, close).await;
}

fn dispatch_stream_text(text: &str, shared: &AttachShared) -> Result<(), Terminal> {
    let frame: Value = serde_json::from_str(text).map_err(|error| {
        Terminal::Protocol(format!(
            "the Remote WebSocket sent a frame that is not JSON: {error}"
        ))
    })?;
    let Some(stream_id) = frame.get("streamId").and_then(Value::as_str) else {
        return Ok(());
    };
    match frame.get("type").and_then(Value::as_str) {
        Some("item") => {
            let value = frame.get("value").cloned().unwrap_or(Value::Null);
            let slot = shared.lock().streams.get(stream_id).cloned();
            let Some(slot) = slot else {
                return Ok(());
            };
            match slot.sender.try_send(StreamEvent::Item(value)) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    shared.lock().streams.remove(stream_id);
                }
                Err(mpsc::error::TrySendError::Full(_)) => {
                    slot.lagged.store(true, Ordering::Release);
                    shared.lock().streams.remove(stream_id);
                    drop(slot);
                    let frame = json!({ "type": "cancel", "streamId": stream_id });
                    if let Ok(text) = serde_json::to_string(&frame) {
                        shared.send_text_nowait(text);
                    }
                }
            }
        }
        Some("end") => {
            if let Some(slot) = shared.lock().streams.remove(stream_id) {
                if slot.sender.try_send(StreamEvent::End).is_err() {
                    slot.lagged.store(true, Ordering::Release);
                }
            }
        }
        Some("error") => {
            let error = match frame.get("error") {
                Some(error) => remote_error(error),
                None => AttachError::Protocol(
                    "a Remote stream error carried no error object".to_string(),
                ),
            };
            if let Some(slot) = shared.lock().streams.remove(stream_id) {
                if slot.sender.try_send(StreamEvent::Error(error)).is_err() {
                    slot.lagged.store(true, Ordering::Release);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn parse_rpc_response(value: Value, rpc_id: &str) -> Result<Value, AttachError> {
    if value.get("type").and_then(Value::as_str) != Some("server-response") {
        return Err(AttachError::Protocol(
            "a Remote call did not answer with a server-response envelope".to_string(),
        ));
    }
    if value.get("rpcId").and_then(Value::as_str) != Some(rpc_id) {
        return Err(AttachError::Protocol(
            "a Remote response carried the wrong rpcId".to_string(),
        ));
    }
    let result = value
        .get("result")
        .ok_or_else(|| AttachError::Protocol("a Remote response carried no result".to_string()))?;
    if result.get("ok") == Some(&Value::Bool(true)) {
        return Ok(result.get("value").cloned().unwrap_or(Value::Null));
    }
    if result.get("ok") == Some(&Value::Bool(false)) {
        let error = result.get("error").cloned().unwrap_or(Value::Null);
        return Err(remote_error(&error));
    }
    Err(AttachError::Protocol(
        "a Remote result was neither ok nor a failure".to_string(),
    ))
}

fn remote_error(error: &Value) -> AttachError {
    AttachError::Remote {
        code: error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("gateway/internal")
            .to_string(),
        message: error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Remote call failed")
            .to_string(),
        details: error.get("details").cloned().unwrap_or(Value::Null),
    }
}

fn list_sessions_payload() -> Value {
    // Upstream's generated `session/list` signature names its only parameter
    // `_request`; the Remote payload must carry exactly that one argument.
    json!({ "args": { "_request": {} } })
}

fn follow_request(session_id: &str, options: &FollowOptions) -> Value {
    let mut request = json!({
        "address": { "kind": "session", "sessionId": session_id }
    });
    if let Some(max_messages) = options.max_messages {
        request["maxMessages"] = json!(max_messages);
    }
    if options.assistant_stream {
        request["assistantStream"] = json!(true);
    }
    request
}

fn follow_open_frame(stream_id: &str, request: Value) -> Value {
    json!({
        "type": "open",
        "streamId": stream_id,
        "endpoint": "session/follow",
        "payload": { "args": { "request": request } }
    })
}

fn resolve_mux_url(base: &Url, location: &str) -> Result<Url, AttachError> {
    let mut ws = base
        .join(location)
        .map_err(|error| AttachError::Config(format!("cannot resolve Mux URL: {error}")))?;
    let same_origin = ws.host_str() == base.host_str()
        && ws.port_or_known_default() == base.port_or_known_default()
        && ws.username().is_empty()
        && ws.password().is_none();
    if !same_origin || !is_loopback_host(&ws) {
        return Err(AttachError::Config(
            "the Mux location must stay on the same loopback origin as the attach base URL"
                .to_string(),
        ));
    }
    match ws.scheme() {
        "http" => ws
            .set_scheme("ws")
            .map_err(|_| AttachError::Config("cannot convert the Mux URL to ws://".to_string()))?,
        "ws" => {}
        _ => {
            return Err(AttachError::Config(
                "the Mux location is not a plain WebSocket URL".to_string(),
            ));
        }
    }
    Ok(ws)
}

fn is_loopback_host(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.trim_matches(|character| character == '[' || character == ']')
        .parse::<IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_http_targets_are_accepted() {
        assert!(is_loopback_host(
            &Url::parse("http://127.0.0.1:3080/").unwrap()
        ));
        assert!(is_loopback_host(
            &Url::parse("http://localhost:3080/").unwrap()
        ));
        assert!(is_loopback_host(&Url::parse("http://[::1]:3080/").unwrap()));
        assert!(!is_loopback_host(
            &Url::parse("http://192.168.1.2:3080/").unwrap()
        ));
    }

    #[test]
    fn the_mux_location_must_stay_on_the_loopback_origin() {
        let base = Url::parse("http://127.0.0.1:3080/").unwrap();
        assert_eq!(
            resolve_mux_url(&base, "./api/remote.mux").unwrap().as_str(),
            "ws://127.0.0.1:3080/api/remote.mux"
        );
        assert_eq!(
            resolve_mux_url(&base, "ws://127.0.0.1:3080/api/remote.mux")
                .unwrap()
                .as_str(),
            "ws://127.0.0.1:3080/api/remote.mux"
        );
        for location in [
            "http://192.168.1.10:3080/api/remote.mux",
            "ws://attacker.example/api/remote.mux",
            "http://localhost:3080/api/remote.mux",
            "http://127.0.0.1:9999/api/remote.mux",
            "//attacker.example/api/remote.mux",
            "https://127.0.0.1:3080/api/remote.mux",
            "wss://127.0.0.1:3080/api/remote.mux",
        ] {
            assert!(
                matches!(
                    resolve_mux_url(&base, location),
                    Err(AttachError::Config(_))
                ),
                "location should be refused: {location}"
            );
        }
    }

    #[test]
    fn the_follow_request_uses_the_web_remote_shape() {
        let request = follow_request(
            "session-1",
            &FollowOptions::default()
                .with_max_messages(80)
                .with_assistant_stream(true),
        );
        assert_eq!(
            request,
            json!({
                "address": { "kind": "session", "sessionId": "session-1" },
                "maxMessages": 80,
                "assistantStream": true
            })
        );
        assert_eq!(
            follow_request(
                "session-2",
                &FollowOptions::default().with_assistant_stream(false)
            ),
            json!({ "address": { "kind": "session", "sessionId": "session-2" } })
        );
        assert_eq!(
            follow_open_frame("stream-1", request),
            json!({
                "type": "open",
                "streamId": "stream-1",
                "endpoint": "session/follow",
                "payload": {
                    "args": {
                        "request": {
                            "address": { "kind": "session", "sessionId": "session-1" },
                            "maxMessages": 80,
                            "assistantStream": true
                        }
                    }
                }
            })
        );
    }

    #[test]
    fn the_list_request_uses_the_web_remote_shape() {
        assert_eq!(
            list_sessions_payload(),
            json!({ "args": { "_request": {} } })
        );
    }

    #[test]
    fn a_remote_response_is_unwrapped_and_errors_keep_their_code() {
        let ok = json!({
            "type": "server-response",
            "rpcId": "r1",
            "result": { "ok": true, "value": { "items": [] } }
        });
        assert_eq!(
            parse_rpc_response(ok, "r1").unwrap(),
            json!({ "items": [] })
        );
        let failed = json!({
            "type": "server-response",
            "rpcId": "r2",
            "result": {
                "ok": false,
                "error": { "code": "session/not-found", "message": "missing", "details": {} }
            }
        });
        let error = parse_rpc_response(failed, "r2").unwrap_err();
        assert!(
            matches!(error, AttachError::Remote { ref code, .. } if code == "session/not-found")
        );
    }

    #[test]
    fn the_config_debug_redacts_its_token() {
        let config = AttachConfig::new("http://127.0.0.1:3080/", "live-secret-token")
            .with_request_timeout(Duration::from_secs(5));
        let rendered = format!("{config:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("live-secret-token"));
    }
}
