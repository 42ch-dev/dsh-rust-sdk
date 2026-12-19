//! Process-ownership and lifecycle observations: tree termination, forced
//! close, status/exit events, live stderr, and the startup server identity.

mod common;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use deepseek_harness_sdk::{
    ClosePolicy, DeepSeekHarness, Error, HarnessClient, LaunchSpec, ProcessStatus,
};
use uuid::Uuid;

use common::fake_runtime::{
    emit_stderr, exit, expect, harness_config, ignore_all, respond, server_info_result,
    sleep_forever_bin, spawn_child_bin, test_temp_root, test_timeouts, FakeRuntime,
};

fn process_exists(pid: u32) -> bool {
    #[cfg(unix)]
    {
        use nix::sys::signal::kill;
        use nix::unistd::Pid;

        kill(Pid::from_raw(pid as i32), None).is_ok()
    }

    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &filter, "/NH", "/FO", "CSV"])
            .output();
        match output {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stdout);
                let wanted = pid.to_string();
                text.split(',')
                    .any(|field| field.trim_matches('"').trim() == wanted)
            }
            // A missing tasklist cannot prove the pid is gone; fail the
            // eventual "gone" poll rather than claiming the tree was reaped.
            Err(_) => true,
        }
    }
}

async fn wait_until_gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if !process_exists(pid) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "pid {pid} survived the forced close"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_for_pids(path: &Path) -> (u32, u32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            let mut lines = text.lines();
            let parent = lines.next().and_then(|line| line.parse().ok());
            let child = lines.next().and_then(|line| line.parse().ok());
            if let (Some(parent), Some(child)) = (parent, child) {
                return (parent, child);
            }
        }
        assert!(
            Instant::now() < deadline,
            "spawn-child never recorded both pids at {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn forced_close_terminates_the_runtime_process_tree() {
    let tag = Uuid::new_v4();
    let trigger = test_temp_root().join(format!("tree-trigger-{tag}"));
    let pid_file = test_temp_root().join(format!("tree-pids-{tag}"));
    let spec = LaunchSpec {
        program: PathBuf::from(spawn_child_bin()),
        args: vec![
            OsString::from(sleep_forever_bin()),
            pid_file.clone().into_os_string(),
            trigger.clone().into_os_string(),
        ],
        envs: HashMap::new(),
        cwd: None,
    };

    let mut client = HarnessClient::spawn(spec, test_timeouts()).expect("spawn tree fixture");
    let monitor = client.process_monitor();
    assert!(monitor.pid() > 0);

    // The fixture waits for this file before spawning its child; creating it
    // only after spawn returns guarantees containment is attached first.
    std::fs::write(&trigger, "go").expect("trigger child spawn");
    let (parent, child) = wait_for_pids(&pid_file).await;
    assert_eq!(monitor.pid(), parent, "the recorded parent is the runtime");

    assert!(process_exists(parent), "runtime parent must be alive");
    assert!(process_exists(child), "grandchild must be alive");

    let started = Instant::now();
    client
        .close_with(ClosePolicy::Forced)
        .await
        .expect("forced close reaps the runtime");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "forced close must not wait for cooperative shutdown/EOF: {:?}",
        started.elapsed()
    );

    wait_until_gone(parent).await;
    wait_until_gone(child).await;

    let exit = monitor.wait_for_exit().await.expect("exit is published");
    assert!(!exit.success, "forced termination is not a successful exit");
    assert!(
        matches!(monitor.status(), ProcessStatus::Exited(observed) if observed == exit),
        "status must expose the same exit event: {:?}",
        monitor.status()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unix_sigterm_escalation_is_not_reported_as_clean_success() {
    // A runtime that ignores stdin EOF and catches SIGTERM by exiting 0 is
    // still an escalated, forced termination: the close ladder has already
    // passed the cooperative deadline, so its exit must not read as success.
    let spec = LaunchSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec![
            OsString::from("-c"),
            OsString::from("trap 'exit 0' TERM; while :; do sleep 1; done"),
        ],
        envs: HashMap::new(),
        cwd: None,
    };
    let mut client = HarnessClient::spawn(spec, test_timeouts()).expect("spawn shell runtime");
    let monitor = client.process_monitor();

    client
        .close()
        .await
        .expect("graceful close escalates and reaps the shell");

    let exit = monitor.wait_for_exit().await.expect("exit is published");
    assert_eq!(exit.code, Some(0), "the shell fixture exits with code 0");
    assert!(
        !exit.success,
        "an exit after the EOF grace was escalated and must not be success"
    );
}

#[tokio::test]
async fn natural_exit_is_observable_without_a_request() {
    let mut rt = FakeRuntime::spawn(&[exit(0)]).expect("spawn fake runtime");
    let monitor = rt.client.process_monitor();
    let exit = tokio::time::timeout(Duration::from_secs(5), monitor.wait_for_exit())
        .await
        .expect("exit is published without waiting on a request")
        .expect("exit channel stays live");
    assert_eq!(exit.code, Some(0));
    assert!(exit.success);
    assert_eq!(monitor.status(), ProcessStatus::Exited(exit));
    rt.client.close().await.expect("close after runtime exit");
}

#[tokio::test]
async fn live_stderr_and_the_captured_tail_are_available() {
    let mut rt = FakeRuntime::spawn(&[
        expect("initialize"),
        emit_stderr("live stderr line"),
        respond(server_info_result()),
        ignore_all(),
    ])
    .expect("spawn fake runtime");
    let monitor = rt.client.process_monitor();
    let mut stderr = monitor.subscribe_stderr();

    rt.client
        .initialize("/tmp", "deepseek", "deepseek-chat", None, None)
        .await
        .expect("initialize succeeds");

    let line = tokio::time::timeout(Duration::from_secs(2), stderr.recv())
        .await
        .expect("stderr line arrives")
        .expect("stderr stream is live");
    assert_eq!(line, "live stderr line");
    assert!(
        monitor.stderr_tail().contains("live stderr line"),
        "the retained tail must contain the captured line: {:?}",
        monitor.stderr_tail()
    );

    rt.client.close().await.expect("clean close");
    match tokio::time::timeout(Duration::from_secs(2), stderr.recv()).await {
        Ok(Err(Error::TransportClosed(_))) => {}
        Ok(Ok(line)) => panic!("stderr delivered after close: {line:?}"),
        Ok(Err(other)) => panic!("expected TransportClosed, got {other:?}"),
        Err(_) => panic!("stderr subscription did not close with the client"),
    }
}

#[tokio::test]
async fn high_level_exposes_server_info_and_the_process_observer() {
    let config = harness_config(&[
        expect("initialize"),
        respond(server_info_result()),
        ignore_all(),
    ])
    .expect("serialize startup scenario");
    let mut harness = DeepSeekHarness::start(config)
        .await
        .expect("harness starts");
    assert_eq!(
        harness.server_info().version.as_deref(),
        Some("0.0.1"),
        "the startup handshake serverInfo must be retained"
    );
    let monitor = harness.process_monitor();
    assert!(monitor.pid() > 0);
    assert!(monitor.is_running());

    harness.close().await.expect("clean close");
    assert!(
        !monitor.is_running(),
        "close must publish the terminal status to the retained observer"
    );
    assert!(
        monitor.wait_for_exit().await.is_ok(),
        "the retained observer must resolve after close"
    );
}
