//! Environment-gated live check for the optional `attach` adapter.
//!
//! Point it at a running DSH web harness:
//!
//! ```text
//! DSH_WEB_ATTACH_URL=http://127.0.0.1:3080/
//! DSH_WEB_ATTACH_TOKEN=<the token from the printed dsh web: URL>
//! cargo test --features attach --test web_attach -- --nocapture
//! ```
//!
//! `DSH_WEB_ATTACH_SESSION_ID` optionally selects the session to follow;
//! otherwise the first listed session is used. Without the URL and token the
//! test skips with an explicit notice, like the real-runtime tiers. It never
//! prints the token.

#![cfg(feature = "attach")]

use std::time::Duration;

use deepseek_harness_sdk::{AttachClient, AttachConfig, FollowOptions};

#[tokio::test]
async fn attach_lists_sessions_and_follows_a_snapshot() {
    let (Ok(url), Ok(token)) = (
        std::env::var("DSH_WEB_ATTACH_URL"),
        std::env::var("DSH_WEB_ATTACH_TOKEN"),
    ) else {
        eprintln!("web_attach skipped: set DSH_WEB_ATTACH_URL and DSH_WEB_ATTACH_TOKEN");
        return;
    };
    let mut client = AttachClient::connect(
        AttachConfig::new(url, token).with_request_timeout(Duration::from_secs(20)),
    )
    .await
    .expect("attach to the running web harness");

    let sessions = client.list_sessions().await.expect("list web sessions");
    if sessions.is_empty() {
        eprintln!("web_attach skipped: the running web harness has no sessions");
        client.close().await.expect("close the attach client");
        return;
    }
    let selected = std::env::var("DSH_WEB_ATTACH_SESSION_ID")
        .ok()
        .filter(|session_id| !session_id.is_empty());
    let target = match &selected {
        Some(session_id) => sessions
            .iter()
            .find(|session| &session.session_id == session_id)
            .unwrap_or_else(|| panic!("no listed session has id {session_id}")),
        None => &sessions[0],
    };

    let mut follow = client
        .follow_session(
            &target.session_id,
            FollowOptions::default()
                .with_assistant_stream(true)
                .with_max_messages(5),
        )
        .await
        .expect("open a session follow stream");
    let frame = follow
        .next()
        .await
        .expect("read the opening follow frame")
        .expect("follow opened with a snapshot");
    assert_eq!(
        frame.get("type").and_then(|value| value.as_str()),
        Some("snapshot")
    );
    assert!(frame
        .get("records")
        .is_some_and(|records| records.is_array()));
    follow.cancel().await.expect("cancel the follow stream");
    client.close().await.expect("close the attach client");
}
