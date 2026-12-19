//! Windows launcher coverage: a directly executable `.exe` is accepted, while
//! npm's script shims are rejected with an actionable configuration error
//! before `CreateProcess` can turn them into an opaque OS failure.
//!
//! The companion unit test in `src/platform.rs` locks the
//! `CREATE_NO_WINDOW` creation flags used by the same spawn path.

#![cfg(windows)]

mod common;

use std::collections::HashMap;
use std::path::PathBuf;

use deepseek_harness_sdk::{Error, HarnessClient, LaunchSpec};
use uuid::Uuid;

use common::fake_runtime::{sleep_forever_bin, test_temp_root, test_timeouts};

fn spec(program: PathBuf) -> LaunchSpec {
    LaunchSpec {
        program,
        args: Vec::new(),
        envs: HashMap::new(),
        cwd: None,
    }
}

#[tokio::test]
async fn launches_a_directly_executable_exe_runtime() {
    let program = PathBuf::from(sleep_forever_bin());
    assert_eq!(
        program
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.eq_ignore_ascii_case("exe")),
        Some(true),
        "the Cargo fixture should be a .exe on Windows: {program:?}"
    );

    let mut client =
        HarnessClient::spawn(spec(program), test_timeouts()).expect("a direct .exe must launch");
    client.close().await.expect("close must reap the fixture");
}

#[test]
fn rejects_npm_cmd_shim_with_an_actionable_message() {
    let shim = test_temp_root().join(format!("dsh-npm-shim-{}.cmd", Uuid::new_v4()));
    std::fs::write(&shim, "@echo off\r\nexit /b 0\r\n").expect("write .cmd shim");

    let err = HarnessClient::spawn(spec(shim.clone()), test_timeouts())
        .expect_err("npm's .cmd shim must be rejected");
    match err {
        Error::Config(message) => {
            assert!(message.contains("npm"), "message names npm: {message}");
            assert!(
                message.contains(".exe"),
                "message names the .exe route: {message}"
            );
            assert!(
                message.contains("Win32 executable"),
                "message explains the failure: {message}"
            );
            assert!(
                message.contains(&shim.display().to_string()),
                "message names the rejected target: {message}"
            );
        }
        other => panic!("expected Error::Config, got {other:?}"),
    }
}

#[test]
fn rejects_the_extensionless_npm_shell_shim() {
    let shim = test_temp_root().join(format!("dsh-shell-shim-{}", Uuid::new_v4()));
    std::fs::write(&shim, "#!/bin/sh\nexit 0\n").expect("write extensionless shell shim");

    let err = HarnessClient::spawn(spec(shim), test_timeouts())
        .expect_err("npm's extensionless shell shim must be rejected");
    match err {
        Error::Config(message) => {
            assert!(
                message.contains("shell-script shim"),
                "message classifies the shim: {message}"
            );
            assert!(message.contains("npm"), "message names npm: {message}");
            assert!(
                message.contains(".exe"),
                "message names the .exe route: {message}"
            );
        }
        other => panic!("expected Error::Config, got {other:?}"),
    }
}
