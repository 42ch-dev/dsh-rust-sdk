---
category: Changed
---
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.3.0-rc.2`. The SDK wire surface is unchanged: `packages/sdk/{protocol,client,server}/src`, `python/sdk`, and `apps/cli/src` are byte-identical to `0.3.0-rc.1`, so the crate still sends the same six methods and models four notifications.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-preset`/`sdk-minimal` profiles, `$DSH_HOME/sessions`, and the same Node floor); the new `cua-mcp` profile is additive and no crate obligation names it.
- The verified-runtime table and both `.mstar/specs/` baselines record `0.3.0-rc.2`; no Rust source or public-API change.
