---
category: Changed
---
- The CI keyless handshake now verifies `@deepseek-ai/dsh@0.4.0-rc.1`. The SDK wire surface is unchanged from `0.3.0-rc.3`: `packages/sdk/protocol/src` is byte-identical, `packages/sdk/client/src` and `packages/sdk/server/src` changed comments and internal types only, and `python/sdk/src` is unchanged, so the crate still sends the same seven methods and models four notifications.
- The launch contract is unchanged: `apps/cli/src` is no longer byte-identical (comments, profile-context version/telemetry plumbing, template lookup typing), but the six launcher flags, the mandatory `--profile`, the `sdk`/`sdk-preset`/`sdk-minimal`/`cua-mcp` profiles, `$DSH_HOME/sessions`, and the Node floor all stand.
- The verified-runtime table and the `.agents/specs/` baselines record `0.4.0-rc.1`; no Rust source or public-API change.
