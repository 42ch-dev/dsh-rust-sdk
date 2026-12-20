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
//! Only plain loopback HTTP is supported. The web listener's TLS mode is
//! deliberately not accepted here: a TLS listener needs a certificate policy
//! and a TLS stack that this optional adapter does not ship.
//!
//! The adapter is behind the `attach` Cargo feature so the normal SDK build
//! remains a stdio client with no web transport dependencies.

use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::header::{LOCATION, SET_COOKIE};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

/// Configuration for attaching to a running DSH web application.
#[derive(Clone)]
pub struct AttachConfig {
    /// The loopback origin printed by the web harness, e.g.
    /// `http://127.0.0.1:3080/`. The launch token is not part of this value.
    pub base_url: String,
    /// The live launch token from the printed `?token=...` URL.
    pub token: String,
    /// Optional bound for the `/connect` exchange and each unary Remote call.
    /// `None` waits indefinitely, matching the stdio client's default.
    pub request_timeout: Option<Duration>,
}

impl fmt::Debug for AttachConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AttachConfig")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .field("request_timeout", &self.request_timeout)
            .finish()
    }
}

/// Errors raised while attaching to or reading from a running DSH web app.
#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    /// The attach configuration is not a supported loopback target.
    #[error("invalid attach configuration: {0}")]
    Config(String),
    /// The launch token was refused or the `/connect` exchange failed.
    #[error("attach authentication failed: {0}")]
    Auth(String),
    /// An HTTP transport or non-success response failed.
    #[error("attach HTTP failure: {0}")]
    Http(String),
    /// The WebSocket transport failed or closed unexpectedly.
    #[error("attach WebSocket failure: {0}")]
    WebSocket(String),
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

/// One row of the web application's `session/list` response.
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
#[derive(Debug, Clone)]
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

/// A connected web attach client. It owns one authenticated API WebSocket for
/// as long as it lives; dropping it closes the socket and ends the API Peer.
pub struct AttachClient {
    base_url: Url,
    cookie: String,
    http: reqwest::Client,
    request_timeout: Option<Duration>,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl AttachClient {
    /// Exchange the web launch token for an API cookie and establish the
    /// authenticated `/api/remote.mux` WebSocket.
    ///
    /// The token is a live credential: it is carried only in the `/connect`
    /// request, never logged by this module, and this client never writes it
    /// to disk. Only a loopback `http://` origin is accepted.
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
        base.set_query(None);
        base.set_fragment(None);
        if !base.path().ends_with('/') {
            let path = format!("{}/", base.path());
            base.set_path(&path);
        }

        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| AttachError::Http(error.to_string()))?;
        let mut connect = base
            .join("connect")
            .map_err(|error| AttachError::Config(format!("cannot resolve /connect: {error}")))?;
        connect
            .query_pairs_mut()
            .append_pair("token", config.token.trim())
            .append_pair("interactions", "none");
        let mut request = http.get(connect);
        if let Some(timeout) = config.request_timeout {
            request = request.timeout(timeout);
        }
        let response = request
            .send()
            .await
            .map_err(|error| AttachError::Http(format!("/connect: {}", error.without_url())))?;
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

        let mut ws = base
            .join(location)
            .map_err(|error| AttachError::Config(format!("cannot resolve Mux URL: {error}")))?;
        match ws.scheme() {
            "http" => ws.set_scheme("ws").map_err(|_| {
                AttachError::Config("cannot convert the Mux URL to ws://".to_string())
            })?,
            "ws" => {}
            _ => {
                return Err(AttachError::Config(
                    "the Mux location is not a plain WebSocket URL".to_string(),
                ));
            }
        }
        let origin = base.origin().ascii_serialization();
        let mut request = ws
            .as_str()
            .into_client_request()
            .map_err(|error| AttachError::WebSocket(error.to_string()))?;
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
        let (socket, _) = connect_async(request)
            .await
            .map_err(|error| AttachError::WebSocket(error.to_string()))?;

        Ok(Self {
            base_url: base,
            cookie,
            http,
            request_timeout: config.request_timeout,
            socket,
        })
    }

    /// Read the web application's visible Session rows.
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>, AttachError> {
        let value = self.call("session/list", json!({ "_request": {} })).await?;
        let list: SessionListValue = serde_json::from_value(value)?;
        Ok(list.items)
    }

    /// Follow one Session's durable log and, by default, its live assistant
    /// streaming frames. The first yielded frame is normally the opening
    /// `snapshot` carrying the session history.
    pub async fn follow_session(
        &mut self,
        session_id: &str,
        options: FollowOptions,
    ) -> Result<FollowHandle<'_>, AttachError> {
        let mut request = json!({
            "address": { "kind": "session", "sessionId": session_id }
        });
        if let Some(max_messages) = options.max_messages {
            request["maxMessages"] = json!(max_messages);
        }
        if options.assistant_stream {
            request["assistantStream"] = json!(true);
        }
        let stream_id = Uuid::new_v4().simple().to_string();
        self.send_frame(json!({
            "type": "open",
            "streamId": stream_id,
            "endpoint": "session/follow",
            "payload": { "args": { "request": request } }
        }))
        .await?;
        Ok(FollowHandle {
            client: self,
            stream_id,
        })
    }

    async fn call(&self, endpoint: &str, args: Value) -> Result<Value, AttachError> {
        let rpc_id = Uuid::new_v4().to_string();
        let url = self
            .base_url
            .join(&format!("api/{endpoint}"))
            .map_err(|error| AttachError::Config(format!("cannot resolve {endpoint}: {error}")))?;
        let envelope = json!({
            "type": "client-request",
            "rpcId": rpc_id,
            "method": endpoint,
            "payload": { "args": args }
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
            .map_err(|error| AttachError::Http(format!("{endpoint}: {error}")))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(AttachError::Auth(format!(
                "{endpoint} rejected the API cookie"
            )));
        }
        if !status.is_success() {
            return Err(AttachError::Http(format!(
                "{endpoint} answered HTTP {}",
                status.as_u16()
            )));
        }
        let value: Value = response
            .json()
            .await
            .map_err(|error| AttachError::Http(format!("{endpoint}: {error}")))?;
        parse_rpc_response(value, &rpc_id)
    }

    async fn send_frame(&mut self, frame: Value) -> Result<(), AttachError> {
        let text = serde_json::to_string(&frame)?;
        self.socket
            .send(Message::Text(text.into()))
            .await
            .map_err(|error| AttachError::WebSocket(error.to_string()))
    }
}

/// One active `session/follow` stream. The stream borrows its client because
/// the API multiplexes logical streams over the client's single WebSocket.
pub struct FollowHandle<'a> {
    client: &'a mut AttachClient,
    stream_id: String,
}

impl FollowHandle<'_> {
    /// Read the next frame from this follow stream. `Ok(None)` means the
    /// server ended the stream cleanly.
    pub async fn next(&mut self) -> Result<Option<Value>, AttachError> {
        loop {
            let Some(message) = self.client.socket.next().await else {
                return Err(AttachError::WebSocket(
                    "the Remote WebSocket closed".to_string(),
                ));
            };
            let message = message.map_err(|error| AttachError::WebSocket(error.to_string()))?;
            match message {
                Message::Text(text) => {
                    let frame: Value = serde_json::from_str(text.as_str())?;
                    let Some(stream_id) = frame.get("streamId").and_then(Value::as_str) else {
                        continue;
                    };
                    if stream_id != self.stream_id {
                        continue;
                    }
                    match frame.get("type").and_then(Value::as_str) {
                        Some("item") => {
                            return Ok(Some(frame.get("value").cloned().unwrap_or(Value::Null)));
                        }
                        Some("end") => return Ok(None),
                        Some("error") => {
                            if let Some(error) = frame.get("error") {
                                return Err(remote_error(error));
                            }
                            return Err(AttachError::Protocol(
                                "a Remote stream error carried no error object".to_string(),
                            ));
                        }
                        _ => continue,
                    }
                }
                Message::Ping(payload) => {
                    self.client
                        .socket
                        .send(Message::Pong(payload))
                        .await
                        .map_err(|error| AttachError::WebSocket(error.to_string()))?;
                }
                Message::Close(_) => {
                    return Err(AttachError::WebSocket(
                        "the Remote WebSocket closed".to_string(),
                    ));
                }
                Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {}
            }
        }
    }

    /// Ask the server to cancel this stream without closing the WebSocket.
    pub async fn cancel(&mut self) -> Result<(), AttachError> {
        let frame = json!({ "type": "cancel", "streamId": self.stream_id });
        self.client.send_frame(frame).await
    }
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
    fn the_follow_request_uses_the_web_remote_shape() {
        let options = FollowOptions {
            assistant_stream: true,
            max_messages: Some(80),
        };
        let mut request = json!({
            "address": { "kind": "session", "sessionId": "session-1" }
        });
        if let Some(max_messages) = options.max_messages {
            request["maxMessages"] = json!(max_messages);
        }
        if options.assistant_stream {
            request["assistantStream"] = json!(true);
        }
        assert_eq!(
            request,
            json!({
                "address": { "kind": "session", "sessionId": "session-1" },
                "maxMessages": 80,
                "assistantStream": true
            })
        );
    }
}
