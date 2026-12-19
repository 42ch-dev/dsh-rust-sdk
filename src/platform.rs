//! Platform-specific launch policy shared by the high- and low-level
//! launch paths.
//!
//! It also owns runtime process containment: every Unix runtime is launched
//! as its own process group (so a close can signal the tree, not only the
//! direct child), and every Windows runtime is assigned to a Job Object with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.

use std::io;
use std::path::Path;

use tokio::process::Child;

use crate::error::Error;

/// Reject Windows launch targets that `CreateProcess` cannot execute directly.
///
/// The SDK intentionally launches the runtime without a shell, so npm's
/// `.cmd`/`.ps1` shims and Node.js scripts are not valid targets. Without this
/// check they fail later as an opaque spawn I/O error (`%1 is not a valid
/// Win32 application`). On other platforms every program is passed through
/// unchanged.
#[cfg(windows)]
pub(crate) fn validate_launch_program(program: &Path) -> Result<(), Error> {
    let Some(kind) = unsupported_windows_kind(program) else {
        return Ok(());
    };
    Err(Error::Config(format!(
        "Windows cannot launch `{}` directly: it is a {kind}, not a Win32 executable. \
         The SDK starts the runtime without a shell, so the npm-installed `dsh.cmd`/ \
         `dsh.ps1` shims are not valid runtime targets. Point Config::dsh_bin, \
         DSH_RUNTIME_BIN, or LaunchSpec::program at a directly executable runtime `.exe`.",
        program.display()
    )))
}

/// No host-specific launch restriction on non-Windows platforms.
#[cfg(not(windows))]
pub(crate) fn validate_launch_program(_program: &Path) -> Result<(), Error> {
    Ok(())
}

/// Classify a Windows program path that is not directly executable.
///
/// Known script extensions are rejected even when the file does not exist yet
/// (so a stale config gets the actionable error). An extensionless target is
/// inspected only when it exists: npm's Windows `bin` directory ships an
/// extensionless shell shim beside the `.cmd`/`.ps1` files, and a PE image
/// (which legitimately may be extensionless) starts with `MZ`.
#[cfg(windows)]
fn unsupported_windows_kind(program: &Path) -> Option<&'static str> {
    use std::io::Read;

    let extension = program
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("cmd" | "bat") => Some("batch-file shim"),
        Some("ps1") => Some("PowerShell shim"),
        Some("js" | "mjs" | "cjs") => Some("Node.js script"),
        Some("vbs" | "wsf") => Some("Windows-script shim"),
        Some(_) => None,
        None if program.is_file() => {
            let mut magic = [0u8; 2];
            let is_pe = std::fs::File::open(program)
                .and_then(|mut file| file.read_exact(&mut magic))
                .is_ok()
                && &magic == b"MZ";
            (!is_pe).then_some("shell-script shim")
        }
        None => None,
    }
}

/// `CREATE_NO_WINDOW`: the console-subsystem runtime runs without a visible
/// console window, so a GUI/desktop host does not get a console flash when it
/// spawns it. Its piped stdio remains usable.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The creation flags applied to every Windows runtime spawn.
#[cfg(windows)]
pub(crate) const RUNTIME_CREATION_FLAGS: u32 = CREATE_NO_WINDOW;

/// Containment for the runtime process tree.
///
/// Unix: the child is a process-group leader (the spawn sets
/// `process_group(0)`), and close signal the group. Windows: the child and
/// its descendants are assigned to a Job Object with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; dropping the guard terminates the
/// whole tree. Dropping the guard also de-arms containment on both platforms,
/// so a normal close always ends with the runtime tree gone.
#[derive(Debug)]
#[cfg(unix)]
pub(crate) struct ProcessGuard {
    pgid: u32,
}

/// Windows Job Object ownership for the runtime process tree.
#[derive(Debug)]
#[cfg(windows)]
pub(crate) struct ProcessGuard {
    job: Option<win32job::Job>,
}

impl ProcessGuard {
    /// Take ownership of a freshly spawned runtime child.
    ///
    /// On Unix this records the process-group id established by the spawn.
    /// On Windows it creates a kill-on-close Job Object and assigns the child
    /// to it. A Windows assignment failure is returned to the caller; the
    /// caller must kill the child it has already spawned.
    pub(crate) fn attach(child: &Child) -> Result<Self, Error> {
        let pid = child.id().ok_or_else(|| {
            Error::Io(io::Error::other(
                "spawned runtime has no process id; it exited before containment could be applied",
            ))
        })?;

        #[cfg(windows)]
        let _ = pid;

        #[cfg(unix)]
        {
            Ok(Self { pgid: pid })
        }

        #[cfg(windows)]
        {
            use win32job::{ExtendedLimitInfo, Job};

            let mut limits = ExtendedLimitInfo::new();
            limits.limit_kill_on_job_close();
            let job = Job::create_with_limit_info(&limits)
                .map_err(|err| Error::Io(io::Error::other(err)))?;
            let handle = child.raw_handle().ok_or_else(|| {
                Error::Io(io::Error::other(
                    "spawned runtime has no process handle; it exited before containment could be applied",
                ))
            })?;
            job.assign_process(handle as isize)
                .map_err(|err| Error::Io(io::Error::other(err)))?;
            Ok(Self { job: Some(job) })
        }
    }

    /// Force-terminate the whole runtime tree (SIGKILL on Unix; closing the
    /// Windows job handle, which kills every associated process).
    pub(crate) fn terminate(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        {
            self.signal(nix::sys::signal::Signal::SIGKILL)
        }

        #[cfg(windows)]
        {
            // Closing the last handle to a kill-on-close job terminates every
            // associated process. The caller still waits for the direct child.
            self.job.take();
            Ok(())
        }
    }

    /// Send SIGTERM to the Unix process group. Windows has no catchable
    /// SIGTERM tier; the close ladder force-terminates after its EOF grace.
    #[cfg(unix)]
    pub(crate) fn graceful(&mut self) -> io::Result<()> {
        self.signal(nix::sys::signal::Signal::SIGTERM)
    }

    #[cfg(unix)]
    fn signal(&self, signal: nix::sys::signal::Signal) -> io::Result<()> {
        use nix::errno::Errno;
        use nix::sys::signal::killpg;
        use nix::unistd::Pid;

        match killpg(Pid::from_raw(self.pgid as i32), signal) {
            Ok(()) | Err(Errno::ESRCH) => Ok(()),
            Err(err) => Err(io::Error::from_raw_os_error(err as i32)),
        }
    }
}

#[cfg(unix)]
impl Drop for ProcessGuard {
    fn drop(&mut self) {
        // The direct child is also killed on drop, but descendants in the
        // runtime's process group must not outlive the client.
        let _ = self.terminate();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn script_runtime_targets_are_rejected_but_exes_pass() {
        for name in [
            "dsh.cmd", "dsh.CMD", "dsh.bat", "dsh.ps1", "dsh.js", "dsh.mjs", "dsh.cjs", "dsh.vbs",
        ] {
            let err = validate_launch_program(Path::new(name))
                .expect_err("script targets must not reach CreateProcess");
            match err {
                Error::Config(message) => {
                    assert!(message.contains("npm"), "message names npm: {message}");
                    assert!(
                        message.contains(".exe"),
                        "message names the .exe route: {message}"
                    );
                    assert!(
                        message.contains("Win32 executable"),
                        "message explains what is missing: {message}"
                    );
                }
                other => panic!("expected a configuration error, got {other:?}"),
            }
        }

        // A directly executable target is left for the spawn layer to launch.
        validate_launch_program(Path::new("dsh.exe")).expect(".exe must be accepted");
        // A bare name is resolved by the platform, not preflighted here. Use a
        // name that cannot collide with a file in the checkout.
        validate_launch_program(Path::new("dsh-bare-runtime-name"))
            .expect("bare names must pass preflight");
    }

    #[test]
    fn runtime_creation_flags_suppress_the_console_window() {
        assert_eq!(
            RUNTIME_CREATION_FLAGS & CREATE_NO_WINDOW,
            CREATE_NO_WINDOW,
            "Windows runtime spawns must include CREATE_NO_WINDOW"
        );
    }
}
