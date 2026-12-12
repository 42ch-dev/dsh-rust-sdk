---
category: Changed
---
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.3.0-rc.1`. The SDK wire surface is unchanged: `packages/sdk/protocol/src` and `packages/sdk/client/src` are byte-identical to `0.2.3-alpha.4`, so the crate still sends the same six methods and models four notifications.
- The launch surface is unchanged (six launcher flags, the `sdk`/`sdk-minimal` profiles, `$DSH_HOME/sessions`, and the same Node floor); the new `sdk-preset` profile is additive and no crate obligation names it.
- The verified-runtime table and both `.mstar/specs/` baselines record `0.3.0-rc.1`; no Rust source or public-API change.
