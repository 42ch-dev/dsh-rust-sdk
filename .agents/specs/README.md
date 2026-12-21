# Specs

Current-state normative contracts for this repository. Each page describes what is true now, lives under `<class>/<topic>.md`, and is edited in place when the state changes. Decisions live in `../adr/`; reusable engineering experience lives in `../knowledge/`.

| Spec | Status | Scope |
|------|--------|-------|
| [`runtime/dsh-runtime-launch-contract.md`](runtime/dsh-runtime-launch-contract.md) | Frozen (2026-09-08) | Launch grammar, `DSH_HOME` resolution + Python divergence, child environment, removal list with replacements, `Config` / `RunResult` field sets, error semantics, deferred `runtime-bin-delivery` interaction, verification obligations |
| [`api/dsh-sdk-wire-parity-surface.md`](api/dsh-sdk-wire-parity-surface.md) | Frozen (2026-09-08) | Request methods, notifications, session-tree semantics, content-block vocabulary incl. `file`, field-level Python-parity tables, `reasoningEffort` omit-when-unset, bounded `initialize`, notification callback, documented divergences |
| [`api/dsh-web-remote-attach.md`](api/dsh-web-remote-attach.md) | Current (2026-12-21) | Pinned upstream web Remote API surface for the optional `attach` feature: `/connect` token exchange and cookie lifecycle, `session/list` unary envelope, `/api/remote.mux` stream frames, 2 s Ping heartbeat / cookie revocation, security assumptions, and adapter lifecycle obligations |
| [`runtime/dsh-runtime-process-lifecycle.md`](runtime/dsh-runtime-process-lifecycle.md) | Frozen (2026-12-19) | Process ownership (Unix process group / Windows Job Object), `ProcessMonitor` status/exit/stderr observations, `ClosePolicy`, forced close, server identity, and the additive-API boundary |
| [`architecture/overview.md`](architecture/overview.md) | Current (2026-12-21) | Crate map: owned-runtime architecture, platform behavior, deliberate limits, and the optional attach-to-a-running-web-DSH adapter |

## Reading rules

- The launch and wire specs share one upstream basis (`deepseek-harness` @ `c389f96bf3`) and one normative language (`MUST` / `MUST NOT` are contract; `SHOULD` is strong guidance that a deviation must justify; prose without these words is rationale).
- The web Remote attach spec has its own upstream pin (`deepseek-harness` @ `22a53e17f6b4`, `dsh-v0.3.0-rc.4`); its `path:line` anchors are re-verified at that tag, not at the older stdio wire pin.
- Where the launch and wire specs touch the same surface, `runtime/dsh-runtime-launch-contract.md` owns the field-by-field `Config` / `RunResult` contract (§6.1–§6.2) and `api/dsh-sdk-wire-parity-surface.md` owns the wire half and the parity verdicts (§6), cross-referencing the launch spec rather than restating it.
- An implementation that disagrees with a spec is drift: the spec wins, or the spec is updated in the same change.
- Changing a clause that reverses a documented choice requires a superseding decision record; the re-verification rule at the end of each upstream-grounded spec governs upstream citation drift.
