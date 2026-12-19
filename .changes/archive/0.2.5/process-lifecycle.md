---
category: Added
---
- Add `ProcessMonitor` (from `HarnessClient::process_monitor()` and `DeepSeekHarness::process_monitor()`): runtime pid, running/exit status, `wait_for_exit()`, the retained stderr tail, and a live `StderrSubscription`.
- Contain the runtime process tree on every platform: Unix runtimes are process-group leaders and Windows runtimes are assigned to a kill-on-close Job Object; forced close and drop terminate descendants as well as the direct child.
- Add `ClosePolicy::{Graceful, Forced}` and `close_with()` on both client layers. `close()` remains the graceful path; `Forced` skips shutdown and grace intervals and immediately terminates the runtime tree.
- Retain and expose the startup `serverInfo` through `HarnessClient::server_info()` and `DeepSeekHarness::server_info()`.
- Publish the terminal process state to all waiters from request, read-loop, close, and teardown paths, and mark forced terminations as non-successful even when a Windows Job Object reports exit code 0.
- Mark a Unix close that escalates past the EOF grace as non-successful even when the runtime catches SIGTERM and exits 0, and make pending-request registration reject every terminal process status, including exits observed without a code.
