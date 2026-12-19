//! Runtime process lifecycle observations: status, exit, and stderr.
//!
//! The process handle is independent of the client lock. A caller can hold it
//! after the client is closed to read the final status and captured stderr,
//! and a GUI can poll it without reaching into the protocol client.

use std::sync::{Arc, Mutex};

use tokio::sync::{broadcast, watch};

use crate::error::Error;

use super::{closed_error, lock, SharedState, StderrProducer};

/// The close policy for [`super::HarnessClient::close_with`].
///
/// [`ClosePolicy::Graceful`] runs the full close ladder. [`ClosePolicy::Forced`]
/// skips every cooperative tier and immediately terminates the runtime's
/// process tree (the Unix process group or the Windows Job Object).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosePolicy {
    /// Cooperative `shutdown`, stdin EOF grace, then platform escalation.
    Graceful,
    /// Immediate process-tree termination; no shutdown request or EOF grace.
    Forced,
}

/// The observed outcome of the runtime child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessExit {
    /// The OS exit code, when the child exited normally. `None` means the
    /// child was terminated by a signal, or its exit could not be observed.
    pub code: Option<i32>,
    /// `true` only for an unforced exit with code `0`. A runtime the client
    /// terminated through its forced-close path reports `false` even when the
    /// OS reports code `0` (a Windows Job Object close can do that).
    pub success: bool,
}

/// Current lifecycle status of the runtime process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcessStatus {
    /// The child was spawned and no terminal state has been observed.
    #[default]
    Running,
    /// The child exited (or the client was dropped before its exit could be
    /// observed; see [`ProcessExit::code`]).
    Exited(ProcessExit),
}

impl ProcessStatus {
    /// Whether the runtime is still believed to be running.
    #[must_use]
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    /// The terminal exit, when one has been observed.
    #[must_use]
    pub fn exit(self) -> Option<ProcessExit> {
        match self {
            Self::Running => None,
            Self::Exited(exit) => Some(exit),
        }
    }
}

/// A cloneable observer for the runtime child's process lifecycle and stderr.
///
/// It is created by [`super::HarnessClient::process_monitor`] and is also
/// available from the high-level [`crate::DeepSeekHarness::process_monitor`].
/// It does not hold the client lock, so it remains readable after the client
/// is closed or dropped.
#[derive(Debug, Clone)]
pub struct ProcessMonitor {
    inner: Arc<ProcessMonitorInner>,
}

#[derive(Debug)]
struct ProcessMonitorInner {
    pid: u32,
    state: Arc<Mutex<SharedState>>,
    status_tx: watch::Sender<ProcessStatus>,
    stderr: StderrProducer,
}

impl ProcessMonitor {
    /// Build the monitor for a freshly spawned runtime child.
    pub(super) fn new(pid: u32, state: Arc<Mutex<SharedState>>, stderr: StderrProducer) -> Self {
        let initial = lock(&state).process_status;
        let (status_tx, _) = watch::channel(initial);
        Self {
            inner: Arc::new(ProcessMonitorInner {
                pid,
                state,
                status_tx,
                stderr,
            }),
        }
    }

    /// The operating-system process id of the runtime child.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.inner.pid
    }

    /// The current lifecycle status.
    #[must_use]
    pub fn status(&self) -> ProcessStatus {
        lock(&self.inner.state).process_status
    }

    /// Whether the runtime is still believed to be running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.status().is_running()
    }

    /// Wait until the runtime child reaches its terminal state.
    ///
    /// If the child has already exited, this returns immediately with the
    /// observed status. The future is independent of the client's request and
    /// close paths. It resolves with an error only if the lifecycle channel
    /// is closed before a terminal state is recorded (which an owned monitor
    /// normally prevents).
    ///
    /// # Errors
    ///
    /// Returns [`Error::TransportClosed`] if the lifecycle channel closes
    /// before the runtime exits.
    pub async fn wait_for_exit(&self) -> Result<ProcessExit, Error> {
        let mut changes = self.inner.status_tx.subscribe();
        loop {
            if let ProcessStatus::Exited(exit) = self.status() {
                return Ok(exit);
            }
            if changes.changed().await.is_err() {
                return Err(Error::TransportClosed(
                    "process status channel closed before the runtime exited".into(),
                ));
            }
        }
    }

    /// The retained stderr tail, newest lines last.
    ///
    /// This is the same bounded capture embedded in transport errors; it is
    /// available after the runtime exits so a supervisor can report the last
    /// failure. Empty when the runtime wrote nothing to stderr.
    #[must_use]
    pub fn stderr_tail(&self) -> String {
        let state = lock(&self.inner.state);
        state
            .stderr_tail
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Subscribe to stderr lines as they are captured.
    ///
    /// The stream is bounded and drops the oldest lines when the receiver
    /// falls behind; the retained [`ProcessMonitor::stderr_tail`] remains
    /// available as the authoritative bounded capture. A subscription created
    /// after stderr has closed (runtime exit or client close) is born failed.
    #[must_use]
    pub fn subscribe_stderr(&self) -> StderrSubscription {
        let receiver = lock(&self.inner.stderr)
            .as_ref()
            .map(broadcast::Sender::subscribe);
        StderrSubscription {
            receiver,
            state: Arc::clone(&self.inner.state),
        }
    }

    /// Record a terminal child status once, waking every [`wait_for_exit`]
    /// waiter. Later attempts are ignored so request, read-loop, and close
    /// paths can all report the exit without overwriting the first observation.
    ///
    /// [`wait_for_exit`]: ProcessMonitor::wait_for_exit
    pub(super) fn mark_forced_termination(&self) {
        let mut state = lock(&self.inner.state);
        if state.process_status.is_running() {
            state.forced_termination = true;
        }
    }

    pub(super) fn mark_exit(&self, code: Option<i32>) {
        let status = {
            let mut state = lock(&self.inner.state);
            if state.process_status.is_running() {
                state.exit_code = code;
                let exit = ProcessExit {
                    code,
                    success: !state.forced_termination && code == Some(0),
                };
                state.process_status = ProcessStatus::Exited(exit);
            }
            state.process_status
        };
        self.inner.status_tx.send_replace(status);
    }
}

/// A live stream of runtime stderr lines.
///
/// Created by [`ProcessMonitor::subscribe_stderr`]. Lines are delivered in
/// capture order. If the stream falls behind its bounded channel, the oldest
/// lines are skipped; the retained tail remains available from
/// [`ProcessMonitor::stderr_tail`].
#[derive(Debug)]
pub struct StderrSubscription {
    pub(super) receiver: Option<broadcast::Receiver<String>>,
    pub(super) state: Arc<Mutex<SharedState>>,
}

impl StderrSubscription {
    /// Wait for the next stderr line.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TransportClosed`] once the stderr stream has closed
    /// (runtime exit or client close), carrying the process diagnostics.
    pub async fn recv(&mut self) -> Result<String, Error> {
        let Some(receiver) = self.receiver.as_mut() else {
            return Err(closed_error(
                &lock(&self.state),
                "DeepSeek Harness stderr stream is closed",
            ));
        };
        loop {
            match receiver.recv().await {
                Ok(line) => return Ok(line),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!(
                        skipped,
                        "stderr subscription fell behind; oldest lines skipped"
                    );
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(closed_error(
                        &lock(&self.state),
                        "DeepSeek Harness stderr stream is closed",
                    ));
                }
            }
        }
    }
}
