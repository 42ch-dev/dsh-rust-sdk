---
category: Changed
---
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.2.3-alpha.4`. The wire surface is unchanged: upstream still declares eight request methods and six server-to-client notifications, the crate still sends the same six methods and models four notifications, and the two new optional params (`session/prompt.timeZone`, `session/resume.permissionMode`) are omitted.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-minimal` profiles, and `$DSH_HOME/sessions`), while the CLI's Node floor is now `^24.22.3 || >=26.13.1`; CI runs that exact v24 floor.
- The verified-runtime table records `0.2.3-alpha.4`; no Rust source or public-API change.
