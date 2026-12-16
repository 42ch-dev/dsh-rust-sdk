---
category: Changed
---
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.3.0-rc.3`. The SDK wire surface is unchanged: `packages/sdk/{protocol,client,server}/src`, `python/sdk`, and `apps/cli/src` are byte-identical to `0.3.0-rc.2`, so the crate still sends the same six methods and models four notifications.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-preset`/`sdk-minimal`/`cua-mcp` profiles, `$DSH_HOME/sessions`, and the same Node floor; only the CLI package version line moved).
- The verified-runtime table and both `.mstar/specs/` baselines record `0.3.0-rc.3`; no Rust source or public-API change.
