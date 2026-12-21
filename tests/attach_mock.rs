//! Local mock HTTP + WebSocket tests for the optional `attach` adapter.
//!
//! These tests never touch a real DSH runtime: each starts a loopback server
//! that implements the small Remote API surface the adapter uses (`/connect`,
//! `session/list`, and `/api/remote.mux` with `session/follow` streams).

#![cfg(feature = "attach")]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use deepseek_harness_sdk::{AttachClient, AttachConfig, AttachError, FollowOptions};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "launch-token";
const COOKIE: &str = "mock-cookie";

struct MockConfig {
    expected_token: String,
    connect_location: String,
    connect_status: u16,
    list_status: AtomicU16,
    list_result: StdMutex<Value>,
    ping_interval: Option<Duration>,
    stall_ws: bool,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            expected_token: TOKEN.to_string(),
            connect_location: "./api/remote.mux".to_string(),
            connect_status: 302,
            list_status: AtomicU16::new(200),
            list_result: StdMutex::new(json!({
                "ok": true,
                "value": {
                    "items": [
                        {
                            "sessionId": "session-a",
                            "updatedAt": 1_700_000_000_000u64,
                            "running": true,
                            "blank": false,
                            "cwd": "/tmp/project",
                            "agentAvailable": true
                        },
                        { "sessionId": "session-b", "updatedAt": 1_700_000_000_001u64 }
                    ]
                }
            })),
            ping_interval: None,
            stall_ws: false,
        }
    }
}

struct MockState {
    expected_token: String,
    connect_location: String,
    connect_status: u16,
    list_status: AtomicU16,
    list_result: StdMutex<Value>,
    ping_interval: Option<Duration>,
    stall_ws: bool,
    list_requests: StdMutex<Vec<Value>>,
    client_frames: StdMutex<Vec<Value>>,
    ws_cookie: StdMutex<Option<String>>,
    ws_origin: StdMutex<Option<String>>,
    connect_requests: AtomicUsize,
    ws_connections: AtomicUsize,
    active_ws: AtomicUsize,
    ws_close_frames: AtomicUsize,
    pongs: AtomicUsize,
    last_ping: StdMutex<Option<Vec<u8>>>,
    heartbeat_closed: AtomicBool,
}

impl MockState {
    fn new(config: MockConfig) -> Self {
        Self {
            expected_token: config.expected_token,
            connect_location: config.connect_location,
            connect_status: config.connect_status,
            list_status: config.list_status,
            list_result: config.list_result,
            ping_interval: config.ping_interval,
            stall_ws: config.stall_ws,
            list_requests: StdMutex::new(Vec::new()),
            client_frames: StdMutex::new(Vec::new()),
            ws_cookie: StdMutex::new(None),
            ws_origin: StdMutex::new(None),
            connect_requests: AtomicUsize::new(0),
            ws_connections: AtomicUsize::new(0),
            active_ws: AtomicUsize::new(0),
            ws_close_frames: AtomicUsize::new(0),
            pongs: AtomicUsize::new(0),
            last_ping: StdMutex::new(None),
            heartbeat_closed: AtomicBool::new(false),
        }
    }

    fn recorded_frames(&self) -> Vec<Value> {
        self.client_frames.lock().unwrap().clone()
    }

    fn stream_id_for_session(&self, session_id: &str) -> Option<String> {
        self.recorded_frames().into_iter().find_map(|frame| {
            (frame["type"] == "open"
                && frame["payload"]["args"]["request"]["address"]["sessionId"] == session_id)
                .then(|| frame["streamId"].as_str().map(str::to_owned))
                .flatten()
        })
    }

    fn has_cancel(&self, stream_id: &str) -> bool {
        self.recorded_frames()
            .iter()
            .any(|frame| frame["type"] == "cancel" && frame["streamId"] == stream_id)
    }
}

struct MockServer {
    addr: SocketAddr,
    state: Arc<MockState>,
    task: JoinHandle<()>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockServer {
    fn url(&self) -> String {
        format!("http://{}/", self.addr)
    }

    fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn set_list_status(&self, status: u16) {
        self.state.list_status.store(status, Ordering::SeqCst);
    }

    fn set_list_result(&self, result: Value) {
        *self.state.list_result.lock().unwrap() = result;
    }
}

async fn spawn_mock(config: MockConfig) -> MockServer {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(MockState::new(config));
    let task = tokio::spawn(accept_loop(listener, Arc::clone(&state)));
    MockServer { addr, state, task }
}

async fn accept_loop(listener: TcpListener, state: Arc<MockState>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            handle_connection(stream, state).await;
        });
    }
}

async fn handle_connection(stream: TcpStream, state: Arc<MockState>) {
    // Peek only the request line: `accept_hdr_async` needs to read the same
    // bytes the HTTP path will consume.
    let mut probe = [0u8; 4096];
    let peeked = loop {
        match stream.peek(&mut probe).await {
            Ok(0) | Err(_) => return,
            Ok(n) if probe[..n].windows(2).any(|window| window == b"\r\n") => break n,
            Ok(_) => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    };
    let head = String::from_utf8_lossy(&probe[..peeked]);
    let first_line = head.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method == "GET" && target == "/api/remote.mux" {
        handle_ws(stream, state).await;
    } else {
        handle_http(stream, state).await;
    }
}

struct ParsedHttp {
    stream: TcpStream,
    method: String,
    target: String,
    headers: Vec<String>,
    body: Vec<u8>,
}

async fn read_http_request(stream: TcpStream) -> Option<ParsedHttp> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await.ok()? == 0 {
        return None;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        headers.push(line.trim_end().to_string());
    }
    let content_length = header_value(&headers, "content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).await.ok()?;
    }
    Some(ParsedHttp {
        stream: reader.into_inner(),
        method,
        target,
        headers,
        body,
    })
}

fn header_value<'a>(headers: &'a [String], name: &str) -> Option<&'a str> {
    headers.iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        302 => "Found",
        401 => "Unauthorized",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

async fn write_http(
    stream: &mut TcpStream,
    status: u16,
    content_type: Option<&str>,
    extra_headers: &[(String, String)],
    body: &str,
) {
    let mut response = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        status_reason(status),
        body.len()
    );
    if let Some(content_type) = content_type {
        response.push_str(&format!("Content-Type: {content_type}\r\n"));
    }
    for (name, value) in extra_headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str("\r\n");
    response.push_str(body);
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn handle_http(stream: TcpStream, state: Arc<MockState>) {
    let Some(parsed) = read_http_request(stream).await else {
        return;
    };
    let ParsedHttp {
        mut stream,
        method,
        target,
        headers,
        body,
    } = parsed;
    let url = reqwest::Url::parse(&format!("http://mock.invalid{target}")).unwrap();
    let path = url.path().to_string();

    let mut extra: Vec<(String, String)> = Vec::new();
    let body = if path == "/connect" && method == "GET" {
        state.connect_requests.fetch_add(1, Ordering::SeqCst);
        if state.connect_status != 302 {
            let status = state.connect_status;
            write_http(&mut stream, status, None, &extra, "").await;
            return;
        }
        let tokens: Vec<String> = url
            .query_pairs()
            .filter(|(key, _)| key == "token")
            .map(|(_, value)| value.into_owned())
            .collect();
        let interactions: Vec<String> = url
            .query_pairs()
            .filter(|(key, _)| key == "interactions")
            .map(|(_, value)| value.into_owned())
            .collect();
        if tokens.as_slice() != [state.expected_token.as_str()]
            || interactions.as_slice() != ["none"]
        {
            write_http(&mut stream, 401, None, &extra, "unauthorized").await;
            return;
        }
        extra.push(("Location".to_string(), state.connect_location.clone()));
        extra.push((
            "Set-Cookie".to_string(),
            format!("dsh-auth-mock={COOKIE}; Path=/; HttpOnly; SameSite=Strict"),
        ));
        extra.push(("Cache-Control".to_string(), "no-store".to_string()));
        write_http(&mut stream, 302, None, &extra, "").await;
        return;
    } else if path == "/api/session/list" && method == "POST" {
        let expected_cookie = format!("dsh-auth-mock={COOKIE}");
        let cookie_ok = header_value(&headers, "cookie") == Some(expected_cookie.as_str());
        let ws_alive = state.active_ws.load(Ordering::SeqCst) > 0;
        if !cookie_ok || !ws_alive {
            write_http(&mut stream, 401, None, &extra, "unauthorized").await;
            return;
        }
        let envelope: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        state.list_requests.lock().unwrap().push(envelope.clone());
        let status = state.list_status.load(Ordering::SeqCst);
        if status != 200 {
            write_http(&mut stream, status, None, &extra, "unavailable").await;
            return;
        }
        let result = state.list_result.lock().unwrap().clone();
        json!({
            "type": "server-response",
            "rpcId": envelope.get("rpcId").cloned().unwrap_or(Value::Null),
            "result": result
        })
        .to_string()
    } else {
        write_http(&mut stream, 404, None, &extra, "not found").await;
        return;
    };

    let content_type = (path == "/api/session/list").then_some("application/json");
    write_http(&mut stream, 200, content_type, &extra, &body).await;
}

async fn handle_ws(stream: TcpStream, state: Arc<MockState>) {
    if state.stall_ws {
        // Accept the TCP connection, never complete the upgrade handshake.
        tokio::time::sleep(Duration::from_secs(30)).await;
        return;
    }
    let header_state = Arc::clone(&state);
    let Ok(ws) = accept_hdr_async(
        stream,
        move |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
            let cookie = request
                .headers()
                .get("cookie")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let origin = request
                .headers()
                .get("origin")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            *header_state.ws_cookie.lock().unwrap() = cookie;
            *header_state.ws_origin.lock().unwrap() = origin;
            Ok(response)
        },
    )
    .await
    else {
        return;
    };
    state.ws_connections.fetch_add(1, Ordering::SeqCst);
    state.active_ws.fetch_add(1, Ordering::SeqCst);
    let (mut sink, mut source) = ws.split();
    let ping_interval = state.ping_interval;
    let mut ticker =
        tokio::time::interval(ping_interval.unwrap_or_else(|| Duration::from_secs(3600)));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut awaiting_pong = false;
    let mut missed = 0usize;
    let mut next_ping = 0u8;

    loop {
        tokio::select! {
            incoming = source.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) {
                            state.client_frames.lock().unwrap().push(frame.clone());
                            handle_ws_client_frame(&mut sink, &frame).await;
                        }
                    }
                    Some(Ok(Message::Pong(payload))) => {
                        let expected = state.last_ping.lock().unwrap().clone();
                        if expected.as_deref() == Some(payload.as_ref()) {
                            state.pongs.fetch_add(1, Ordering::SeqCst);
                        }
                        awaiting_pong = false;
                        missed = 0;
                    }
                    Some(Ok(Message::Close(_))) => {
                        state.ws_close_frames.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = sink.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => break,
                }
            }
            _ = ticker.tick(), if ping_interval.is_some() => {
                if awaiting_pong {
                    missed += 1;
                    if missed >= 2 {
                        state.heartbeat_closed.store(true, Ordering::SeqCst);
                        let _ = sink.send(Message::Close(None)).await;
                        break;
                    }
                }
                next_ping = next_ping.wrapping_add(1);
                *state.last_ping.lock().unwrap() = Some(vec![next_ping]);
                if sink.send(Message::Ping(vec![next_ping].into())).await.is_err() {
                    break;
                }
                awaiting_pong = true;
            }
        }
    }
    state.active_ws.fetch_sub(1, Ordering::SeqCst);
}

async fn send_ws_json<S>(sink: &mut S, value: Value) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    sink.send(Message::Text(value.to_string().into()))
        .await
        .is_ok()
}

async fn handle_ws_client_frame<S>(sink: &mut S, frame: &Value)
where
    S: futures_util::Sink<Message> + Unpin,
{
    if frame["type"] != "open" {
        return;
    }
    let Some(stream_id) = frame["streamId"].as_str() else {
        return;
    };
    let session_id = frame["payload"]["args"]["request"]["address"]["sessionId"]
        .as_str()
        .unwrap_or("");
    if session_id == "missing" {
        let _ = send_ws_json(
            sink,
            json!({
                "type": "error",
                "streamId": stream_id,
                "error": {
                    "code": "session/not-found",
                    "message": "missing",
                    "details": { "sessionId": session_id }
                }
            }),
        )
        .await;
        return;
    }
    if session_id == "floods" {
        for seq in 0..600_u64 {
            let sent = send_ws_json(
                sink,
                json!({
                    "type": "item",
                    "streamId": stream_id,
                    "value": { "type": "event", "sessionId": session_id, "seq": seq }
                }),
            )
            .await;
            if !sent {
                return;
            }
        }
        return;
    }
    let _ = send_ws_json(
        sink,
        json!({
            "type": "item",
            "streamId": stream_id,
            "value": {
                "type": "snapshot",
                "sessionId": session_id,
                "records": [],
                "cursor": 0,
                "hasMore": false
            }
        }),
    )
    .await;
    let _ = send_ws_json(
        sink,
        json!({
            "type": "item",
            "streamId": stream_id,
            "value": { "type": "event", "sessionId": session_id, "seq": 1 }
        }),
    )
    .await;
    if session_id == "ends" {
        let _ = send_ws_json(sink, json!({ "type": "end", "streamId": stream_id })).await;
    }
    if session_id == "closes" {
        let _ = sink.send(Message::Close(None)).await;
    }
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition was not met before the deadline"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn connect_to(server: &MockServer, timeout: Duration) -> AttachClient {
    AttachClient::connect(AttachConfig::new(server.url(), TOKEN).with_request_timeout(timeout))
        .await
        .expect("attach to the mock server")
}

#[tokio::test]
async fn non_loopback_and_empty_token_targets_are_rejected_locally() {
    for base_url in [
        "https://127.0.0.1:3080/",
        "http://192.168.1.2:3080/",
        "http://example.com:3080/",
    ] {
        let error = AttachClient::connect(AttachConfig::new(base_url, "secret"))
            .await
            .unwrap_err();
        assert!(
            matches!(error, AttachError::Config(_)),
            "{base_url}: {error}"
        );
    }
    let error = AttachClient::connect(AttachConfig::new("http://127.0.0.1:1/", "   "))
        .await
        .unwrap_err();
    assert!(matches!(error, AttachError::Config(_)), "{error}");
}

#[tokio::test]
async fn userinfo_is_rejected_before_the_connect_exchange() {
    let server = spawn_mock(MockConfig::default()).await;
    for base_url in [
        format!("http://user:pass@{}/", server.addr),
        format!("http://user@{}/", server.addr),
    ] {
        let error = AttachClient::connect(AttachConfig::new(base_url, TOKEN))
            .await
            .unwrap_err();
        assert!(matches!(error, AttachError::Config(_)), "{error}");
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        server.state.connect_requests.load(Ordering::SeqCst),
        0,
        "the launch token must not be sent when the base URL contains userinfo"
    );
}

#[tokio::test]
async fn a_cross_origin_mux_location_is_rejected_before_connecting() {
    let config = MockConfig {
        connect_location: "http://192.168.1.10:3080/api/remote.mux".to_string(),
        ..MockConfig::default()
    };
    let server = spawn_mock(config).await;
    let error = AttachClient::connect(
        AttachConfig::new(server.url(), TOKEN).with_request_timeout(Duration::from_secs(2)),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, AttachError::Config(ref message) if message.contains("same loopback origin")),
        "{error}"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(server.state.ws_connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_refused_token_is_an_auth_error_and_does_not_echo_the_token() {
    let config = MockConfig {
        expected_token: "good-token".to_string(),
        ..MockConfig::default()
    };
    let server = spawn_mock(config).await;
    let error = AttachClient::connect(
        AttachConfig::new(server.url(), "bad-secret-token")
            .with_request_timeout(Duration::from_secs(2)),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, AttachError::Auth(_)), "{error}");
    assert!(!format!("{error}").contains("bad-secret-token"));
    assert!(!format!("{error:?}").contains("bad-secret-token"));
}

#[tokio::test]
async fn a_connect_transport_error_does_not_leak_the_token() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let secret = "super-secret-launch-token";
    let error = AttachClient::connect(
        AttachConfig::new(format!("http://{addr}/"), secret)
            .with_request_timeout(Duration::from_millis(500)),
    )
    .await
    .unwrap_err();
    assert!(
        std::error::Error::source(&error).is_some(),
        "the transport error should preserve its source"
    );

    let mut rendered = vec![format!("{error}"), format!("{error:?}")];
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        rendered.push(format!("{cause}"));
        rendered.push(format!("{cause:?}"));
        source = cause.source();
    }
    for text in rendered {
        assert!(!text.contains(secret), "token leaked in: {text}");
    }
}

#[tokio::test]
async fn list_sessions_unwraps_rows_and_surfaces_401_and_remote_errors() {
    let server = spawn_mock(MockConfig::default()).await;
    let mut client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;
    let debug = format!("{client:?}");
    assert!(debug.contains("<redacted>"));
    assert!(!debug.contains(COOKIE));

    let expected_origin = server.origin();
    assert_eq!(
        server.state.ws_origin.lock().unwrap().as_deref(),
        Some(expected_origin.as_str())
    );
    assert!(server
        .state
        .ws_cookie
        .lock()
        .unwrap()
        .as_deref()
        .is_some_and(|cookie| cookie.contains(&format!("dsh-auth-mock={COOKIE}"))));

    let sessions = client.list_sessions().await.expect("list sessions");
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].session_id, "session-a");
    assert_eq!(sessions[0].cwd.as_deref(), Some("/tmp/project"));
    assert_eq!(sessions[0].updated_at, 1_700_000_000_000);
    assert!(sessions[0].running);
    assert!(sessions[0].agent_available);
    assert_eq!(sessions[1].session_id, "session-b");
    assert!(sessions[1].cwd.is_none());

    let recorded = server.state.list_requests.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0]["type"], "client-request");
    assert_eq!(recorded[0]["method"], "session/list");
    assert_eq!(
        recorded[0]["payload"],
        json!({ "args": { "_request": {} } })
    );

    server.set_list_status(401);
    let error = client.list_sessions().await.unwrap_err();
    assert!(matches!(error, AttachError::Auth(_)), "{error}");

    server.set_list_status(200);
    server.set_list_result(json!({
        "ok": false,
        "error": {
            "code": "session/not-found",
            "message": "missing",
            "details": { "sessionId": "ghost" }
        }
    }));
    let error = client.list_sessions().await.unwrap_err();
    match error {
        AttachError::Remote {
            code,
            message,
            details,
            ..
        } => {
            assert_eq!(code, "session/not-found");
            assert_eq!(message, "missing");
            assert_eq!(details, json!({ "sessionId": "ghost" }));
        }
        other => panic!("expected a Remote error, got {other}"),
    }
    client.close().await.expect("close the attach client");
}

#[tokio::test]
async fn follow_stream_yields_snapshot_events_and_a_clean_end() {
    let server = spawn_mock(MockConfig::default()).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    let mut follow = client
        .follow_session(
            "ends",
            FollowOptions::default()
                .with_assistant_stream(true)
                .with_max_messages(5),
        )
        .await
        .expect("open the follow stream");
    let snapshot = follow.next().await.unwrap().unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(snapshot["sessionId"], "ends");
    let event = follow.next().await.unwrap().unwrap();
    assert_eq!(event["type"], "event");
    assert_eq!(event["seq"], 1);
    assert!(follow.next().await.unwrap().is_none());
    assert!(follow.next().await.unwrap().is_none());

    let open = server
        .state
        .recorded_frames()
        .into_iter()
        .find(|frame| frame["type"] == "open" && frame["endpoint"] == "session/follow")
        .expect("the mock server saw the open frame");
    assert_eq!(
        open["payload"],
        json!({
            "args": {
                "request": {
                    "address": { "kind": "session", "sessionId": "ends" },
                    "maxMessages": 5,
                    "assistantStream": true
                }
            }
        })
    );
}

#[tokio::test]
async fn cancel_after_a_clean_end_is_a_no_op() {
    let server = spawn_mock(MockConfig::default()).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    let mut follow = client
        .follow_session("ends", FollowOptions::default())
        .await
        .expect("open the follow stream");
    while follow.next().await.unwrap().is_some() {}
    let stream_id = server.state.stream_id_for_session("ends").unwrap();

    follow.cancel().await.expect("cancel the ended stream");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !server.state.has_cancel(&stream_id),
        "cancelling an already-ended stream must not send a cancel frame"
    );
}

#[tokio::test]
async fn pending_next_wakes_when_the_client_closes() {
    let server = spawn_mock(MockConfig::default()).await;
    let mut client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    let mut follow = client
        .follow_session("waits", FollowOptions::default())
        .await
        .expect("open the follow stream");
    assert!(follow.next().await.unwrap().is_some());
    assert!(follow.next().await.unwrap().is_some());

    let pending = tokio::time::timeout(Duration::from_secs(2), follow.next());
    let (result, close_result) = tokio::join!(pending, client.close());
    close_result.expect("close the attach client");
    let error = result
        .expect("a pending next must wake when the client closes")
        .unwrap_err();
    assert!(matches!(error, AttachError::Closed), "{error}");
}

#[tokio::test]
async fn pending_next_wakes_when_the_server_closes_the_socket() {
    let server = spawn_mock(MockConfig::default()).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    let mut follow = client
        .follow_session("closes", FollowOptions::default())
        .await
        .expect("open the follow stream");
    let error = loop {
        match tokio::time::timeout(Duration::from_secs(2), follow.next()).await {
            Ok(Ok(Some(_))) => {}
            Ok(Err(error)) => break error,
            Ok(Ok(None)) => panic!("the server closed the socket without a clean stream end"),
            Err(_) => panic!("a pending next hung after the server closed the socket"),
        }
    };
    assert!(matches!(error, AttachError::WebSocket { .. }), "{error}");
}

#[tokio::test]
async fn follow_stream_reports_a_remote_stream_error() {
    let server = spawn_mock(MockConfig::default()).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    let mut follow = client
        .follow_session("missing", FollowOptions::default())
        .await
        .expect("open the follow stream");
    let error = follow.next().await.unwrap_err();
    match error {
        AttachError::Remote {
            code,
            message,
            details,
            ..
        } => {
            assert_eq!(code, "session/not-found");
            assert_eq!(message, "missing");
            assert_eq!(details, json!({ "sessionId": "missing" }));
        }
        other => panic!("expected a Remote error, got {other}"),
    }
}

#[tokio::test]
async fn follow_handles_are_concurrent_and_cancel_cleanly() {
    let server = spawn_mock(MockConfig::default()).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    let (mut first, mut second) = tokio::try_join!(
        client.follow_session("session-a", FollowOptions::default()),
        client.follow_session("session-b", FollowOptions::default())
    )
    .expect("open two follow streams concurrently");
    let (first_snapshot, second_snapshot) = tokio::join!(first.next(), second.next());
    assert_eq!(first_snapshot.unwrap().unwrap()["sessionId"], "session-a");
    assert_eq!(second_snapshot.unwrap().unwrap()["sessionId"], "session-b");

    // The handles do not borrow the client: unary calls remain available.
    assert_eq!(client.list_sessions().await.unwrap().len(), 2);

    wait_until(|| server.state.stream_id_for_session("session-a").is_some()).await;
    let first_stream = server.state.stream_id_for_session("session-a").unwrap();
    let second_stream = server.state.stream_id_for_session("session-b").unwrap();

    // Dropping an active handle sends a cancel frame without awaiting.
    drop(first);
    wait_until(|| server.state.has_cancel(&first_stream)).await;

    // The other stream is unaffected by the dropped one.
    let second_event = second.next().await.unwrap().unwrap();
    assert_eq!(second_event["type"], "event");
    assert_eq!(second_event["sessionId"], "session-b");

    second.cancel().await.expect("cancel the second stream");
    wait_until(|| server.state.has_cancel(&second_stream)).await;
    assert_eq!(client.list_sessions().await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_slow_follow_handle_is_bounded_and_cancelled_without_stopping_the_client() {
    let config = MockConfig {
        ping_interval: Some(Duration::from_millis(50)),
        ..MockConfig::default()
    };
    let server = spawn_mock(config).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    let mut follow = client
        .follow_session("floods", FollowOptions::default())
        .await
        .expect("open the flood stream");
    wait_until(|| server.state.stream_id_for_session("floods").is_some()).await;
    let stream_id = server.state.stream_id_for_session("floods").unwrap();
    wait_until(|| server.state.has_cancel(&stream_id)).await;

    let error = tokio::time::timeout(Duration::from_secs(2), follow.next())
        .await
        .expect("a lagging handle must fail rather than wait for more frames")
        .unwrap_err();
    assert!(
        matches!(error, AttachError::StreamLagged { capacity } if capacity > 0),
        "{error}"
    );

    // The overflow cancelled only the lagging logical stream. The shared mux
    // loop still answers heartbeats, and unary calls still see a live socket.
    wait_until(|| server.state.pongs.load(Ordering::SeqCst) >= 1).await;
    assert!(!server.state.heartbeat_closed.load(Ordering::SeqCst));
    assert_eq!(client.list_sessions().await.unwrap().len(), 2);
    assert_eq!(server.state.active_ws.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn ping_pong_keeps_an_idle_connection_alive() {
    let config = MockConfig {
        ping_interval: Some(Duration::from_millis(150)),
        ..MockConfig::default()
    };
    let server = spawn_mock(config).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    // Idle across several ping intervals; the mock server closes sockets that
    // miss two heartbeats, just like the Gateway's own heartbeat policy.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        !server.state.heartbeat_closed.load(Ordering::SeqCst),
        "the mock server closed the idle socket for missed heartbeats"
    );
    assert!(
        server.state.pongs.load(Ordering::SeqCst) >= 2,
        "the client did not answer the gateway Ping frames while idle"
    );
    assert_eq!(server.state.active_ws.load(Ordering::SeqCst), 1);

    // The mock revokes the cookie when the socket dies, so a successful list
    // after the idle period also proves the WebSocket stayed alive.
    let sessions = client
        .list_sessions()
        .await
        .expect("list sessions after idling on the socket");
    assert_eq!(sessions.len(), 2);
}

#[tokio::test]
async fn close_sends_a_close_frame_and_is_idempotent() {
    let server = spawn_mock(MockConfig::default()).await;
    let mut client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    client.close().await.expect("close the attach client");
    wait_until(|| {
        server.state.ws_close_frames.load(Ordering::SeqCst) >= 1
            && server.state.active_ws.load(Ordering::SeqCst) == 0
    })
    .await;
    client.close().await.expect("closing twice is a no-op");
    let error = client.list_sessions().await.unwrap_err();
    assert!(matches!(error, AttachError::Closed), "{error}");
}

#[tokio::test]
async fn dropping_the_client_closes_the_socket() {
    let server = spawn_mock(MockConfig::default()).await;
    let client = connect_to(&server, Duration::from_secs(2)).await;
    wait_until(|| server.state.active_ws.load(Ordering::SeqCst) == 1).await;

    drop(client);
    wait_until(|| {
        server.state.ws_close_frames.load(Ordering::SeqCst) >= 1
            && server.state.active_ws.load(Ordering::SeqCst) == 0
    })
    .await;
}

#[tokio::test]
async fn websocket_handshake_is_bounded_by_request_timeout() {
    let config = MockConfig {
        stall_ws: true,
        ..MockConfig::default()
    };
    let server = spawn_mock(config).await;
    let started = tokio::time::Instant::now();
    let error = AttachClient::connect(
        AttachConfig::new(server.url(), TOKEN).with_request_timeout(Duration::from_millis(150)),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, AttachError::Timeout { ref operation, .. } if operation == "WebSocket handshake"),
        "{error}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the handshake timeout did not bound connect: {:?}",
        started.elapsed()
    );
}
