//! Fixture: spawn a long-lived child in the same process tree, record both
//! process ids, then sleep forever.
//!
//! Used by the process-ownership test: after the client closes, the recorded
//! child must also be gone. On Unix the child inherits the runtime's process
//! group; on Windows it inherits the runtime's Job Object. A direct-child-only
//! kill leaves it alive.

use std::process::{Command, Stdio};
use std::time::Duration;

fn main() {
    let mut arguments = std::env::args_os().skip(1);
    let child_program = arguments
        .next()
        .expect("spawn-child needs the child executable path");
    let pid_file = arguments
        .next()
        .expect("spawn-child needs the pid-file path");
    let trigger_file = arguments
        .next()
        .expect("spawn-child needs the trigger-file path");

    // The test creates the trigger after HarnessClient::spawn returns, which
    // means containment (Unix process group / Windows Job Object) is already
    // attached before this child is created. Without that gate the fixture
    // could race the parent's Job assignment on Windows.
    let trigger_file = std::path::Path::new(&trigger_file);
    while !trigger_file.exists() {
        std::thread::sleep(Duration::from_millis(10));
    }

    let mut child = Command::new(child_program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the long-lived child");

    let parent = std::process::id();
    let child_pid = child.id();
    std::fs::write(pid_file, format!("{parent}\n{child_pid}\n"))
        .expect("record the parent and child process ids");

    let _keep_child_handle = &mut child;
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}
