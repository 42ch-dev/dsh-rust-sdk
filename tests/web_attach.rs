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
//! Without those two variables the test skips with an explicit notice, like
//! the real-runtime tiers. It never prints the token.

#![cfg(feature = "attach")]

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
    let mut client = AttachClient::connect(AttachConfig {
        base_url: url,
        token,
        request_timeout: Some(std::time::Duration::from_secs(20)),
    })
    .await
    .expect("attach to the running web harness");

    let sessions = client.list_sessions().await.expect("list web sessions");
    assert!(!sessions.is_empty(), "a running web harness has sessions");
    let target = sessions
        .iter()
        .find(|session| {
            session
                .cwd
                .as_deref()
                .is_some_and(|cwd| cwd.ends_with("vn-code"))
        })
        .unwrap_or(&sessions[0]);

    let mut follow = client
        .follow_session(
            &target.session_id,
            FollowOptions {
                assistant_stream: true,
                max_messages: Some(5),
            },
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
}
