//! Reusable `FakeRuntime` scenario harness: spawns the `fake-runtime` fixture
//! binary (a scripted stdio JSON-RPC peer, see `tests/fixtures/fake_runtime.rs`)
//! as a stand-in for the DSH runtime and drives it with [`Directive`] scripts.
//!
//! Consumed by this plan's integration suite (`tests/client_lifecycle.rs`)
//! and by plan 02's `run()` semantics tests — the peer answers real client
//! requests, so the same harness serves any client-level scenario.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use deepseek_harness_sdk::{ClientTimeouts, Config, Error, HarnessClient, LaunchSpec};
use uuid::Uuid;

#[path = "directive.rs"]
mod directive;
pub use directive::Directive;
use serde_json::json;

/// Short ladder timeouts for the integration suite: every close-ladder tier
/// resolves in milliseconds, so escalation scenarios run fast and the
/// request-timeout scenario needs only a short `request_timeout` override.
pub fn test_timeouts() -> ClientTimeouts {
    ClientTimeouts {
        initialize_timeout: None,
        request_timeout: None,
        shutdown_timeout: Duration::from_millis(200),
        eof_grace: Duration::from_millis(300),
        term_grace: Duration::from_millis(300),
    }
}

/// Absolute path to the `fake-runtime` fixture binary. Cargo sets
/// `CARGO_BIN_EXE_<name>` for integration tests at compile time.
pub fn fake_runtime_path() -> &'static str {
    env!("CARGO_BIN_EXE_fake-runtime")
}

/// Absolute path to the `sleep-forever` fixture binary.
pub fn sleep_forever_bin() -> &'static str {
    env!("CARGO_BIN_EXE_sleep-forever")
}

/// Absolute path to the `env-dump` fixture binary.
pub fn env_dump_bin() -> &'static str {
    env!("CARGO_BIN_EXE_env-dump")
}

/// Absolute path to the `spawn-child` fixture binary.
pub fn spawn_child_bin() -> &'static str {
    env!("CARGO_BIN_EXE_spawn-child")
}

/// One per-process temp root for the whole integration suite, so test
/// artifacts (scenario files, harness homes, env dumps) accumulate in a
/// single directory instead of one unique directory per allocation. A
/// stale root from a previous run is removed best-effort on first use, so
/// the system temp dir never holds more than one run's artifacts (F6).
pub fn test_temp_root() -> &'static Path {
    static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
        let root = std::env::temp_dir().join(format!("dsh-sdk-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create the test temp root");
        root
    });
    &ROOT
}

/// A [`LaunchSpec`] running the fake-runtime peer against `script`.
///
/// The scenario is written to a unique temp file and passed via
/// `--patch <path>` (never inline argv — a large scenario exceeds the Linux
/// single-argument limit; see [`write_script_file`]).
pub fn fake_runtime_spec(script: &[Directive]) -> Result<LaunchSpec, serde_json::Error> {
    let script_path = write_script_file(script)?;
    Ok(LaunchSpec {
        program: PathBuf::from(fake_runtime_path()),
        args: vec![OsString::from("--patch"), script_path.into_os_string()],
        envs: HashMap::new(),
        cwd: None,
    })
}

/// Serialize `script` to a unique temp file and return its path.
///
/// The fixture reads its scenario from a file rather than argv: the
/// 4097-notification overflow scenario serializes to >128 KiB of JSON, over
/// the Linux `MAX_ARG_STRLEN` cap for a single argument, which fails the
/// spawn with `Io(Os { code: 7, kind: ArgumentListTooLong })` when the JSON
/// is passed inline (macOS is more permissive, which is why local runs
/// passed). Every scenario goes through the file so the harness behaves
/// uniformly.
fn write_script_file(script: &[Directive]) -> Result<PathBuf, serde_json::Error> {
    let script = serde_json::to_string(script)?;
    let path = test_temp_root().join(format!("dsh-fake-runtime-{}.json", Uuid::new_v4()));
    std::fs::write(&path, script).map_err(serde_json::Error::io)?;
    Ok(path)
}

/// A spawned fake-runtime client with default test timeouts.
pub struct FakeRuntime {
    /// The live client; tests drive it directly.
    pub client: HarnessClient,
}

impl FakeRuntime {
    /// Spawn the fake runtime with `script` and default test timeouts.
    pub fn spawn(script: &[Directive]) -> Result<Self, Error> {
        let client = HarnessClient::spawn(fake_runtime_spec(script)?, test_timeouts())?;
        Ok(Self { client })
    }
}

/// A unique temp directory for the harness home, so the fake-runtime suite
/// never touches a real `~/.dsh`: `DeepSeekHarness::start` creates the
/// resolved home at boot (spec §3.2.5). Lives under the per-run temp root
/// (F6).
fn temp_home_dir() -> PathBuf {
    test_temp_root().join(format!("dsh-sdk-test-home-{}", Uuid::new_v4()))
}

/// A [`Config`] for `DeepSeekHarness::start` that launches the fake-runtime
/// peer against `script`: Python-parity defaults, the suite's fast
/// close-ladder timeouts, and a temp harness home.
///
/// The fake runtime is launched through the real launch model — `dsh_bin`
/// names the fixture and the scenario path rides as a `--patch` (temp file,
/// never inline argv; see [`write_script_file`]).
pub fn harness_config(script: &[Directive]) -> Result<Config, serde_json::Error> {
    let script_path = write_script_file(script)?;
    Ok(Config {
        dsh_bin: Some(fake_runtime_path().to_string()),
        patches: vec![script_path],
        timeouts: test_timeouts(),
        dsh_home: Some(temp_home_dir()),
        ..Config::default()
    })
}

/// The canonical `Session::run` script prefix: the `initialize` handshake
/// (with the Python-parity provider/model defaults locked on the wire) and
/// the `session/prompt` round trip yielding `message_id`. Scenario bodies
/// extend this with their notification sequence.
pub fn run_prefix(message_id: &str) -> Vec<Directive> {
    vec![
        expect_params(
            "initialize",
            json!({"provider": "deepseek-official", "model": "deepseek-v4-flash"}),
        ),
        respond(server_info_result()),
        expect("session/prompt"),
        respond(json!({"messageId": message_id})),
    ]
}

/// The canonical `initialize` success result served by happy-path scripts:
/// the wire-stable identity the client validates against.
pub fn server_info_result() -> serde_json::Value {
    json!({
        "serverInfo": {
            "name": "deepseek-harness-sdk-runtime",
            "version": "0.0.1",
        }
    })
}

// Convenience constructors so scenario scripts read as plain statements.
pub fn expect(method: &str) -> Directive {
    Directive::Expect {
        method: method.to_string(),
        params_contains: None,
    }
}

pub fn expect_params(method: &str, params: serde_json::Value) -> Directive {
    Directive::Expect {
        method: method.to_string(),
        params_contains: Some(params),
    }
}

pub fn respond(result: serde_json::Value) -> Directive {
    Directive::Respond { result }
}

pub fn respond_error(code: i64, message: &str, data: Option<serde_json::Value>) -> Directive {
    Directive::RespondError {
        code,
        message: message.to_string(),
        data,
    }
}

pub fn emit(method: &str, params: serde_json::Value) -> Directive {
    Directive::Emit {
        method: method.to_string(),
        params,
    }
}

pub fn emit_raw(line: &str) -> Directive {
    Directive::EmitRaw {
        line: line.to_string(),
    }
}

pub fn emit_stderr(line: &str) -> Directive {
    Directive::EmitStderr {
        line: line.to_string(),
    }
}

pub fn emit_blank() -> Directive {
    Directive::EmitBlank
}

pub fn ignore_all() -> Directive {
    Directive::IgnoreAll
}

pub fn expect_frame(frame: serde_json::Value) -> Directive {
    Directive::ExpectFrame { frame }
}

pub fn sleep_ms(ms: u64) -> Directive {
    Directive::SleepMs { ms }
}

pub fn exit(code: i32) -> Directive {
    Directive::Exit { code }
}
