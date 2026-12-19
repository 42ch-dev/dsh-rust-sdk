//! Fixture binary: sleeps forever without ever reading stdin.
//!
//! The client's close ladder must therefore escalate past the cooperative
//! `shutdown` request (never answered) and the stdin-EOF grace (never read)
//! to the OS termination step (SIGTERM on Unix, TerminateProcess on Windows).
//! Registered as the `sleep-forever` bin target; integration tests reach it
//! via `env!("CARGO_BIN_EXE_sleep-forever")`.

fn main() {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
