---
category: Fixed
---
- Windows and macOS now run the crate's build, clippy, and test gates in CI alongside Linux; the suite no longer assumes POSIX absolute paths or Unix-only error kinds.
- On Windows, runtime script targets are rejected before launch with an actionable `Error::Config`: npm's `.cmd`/`.ps1` shims, Node.js scripts, and extensionless non-PE shims cannot be started without a shell. Point `Config::dsh_bin` / `DSH_RUNTIME_BIN` at a directly executable runtime `.exe`.
- The runtime child is launched with `CREATE_NO_WINDOW` on Windows, so an embedding GUI or desktop app does not receive a console window.
- Windows close behavior is documented and tested: there is no SIGTERM tier; cooperative shutdown and stdin EOF are attempted first, then the child is force-terminated.
- Spontaneous runtime death on Windows now reliably carries the child exit code into EOF-path transport diagnostics.
