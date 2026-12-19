---
category: Changed
---
- Move the engineering corpus to the `.agents/` layout: specs under `.agents/specs/<class>/<topic>.md`, knowledge under `.agents/knowledge/`, ADRs under `.agents/adr/`; the root `ARCHITECTURE.md` is now the `architecture/overview.md` spec and `Cargo.toml` packages the specs tree.
- Bring the specs to the five-section skeleton and update every cross-reference from `.mstar/specs/` to the `.agents/specs/` paths.
- Fix the documentation follow-ups from #35/#36: freeze the process-lifecycle spec, document the Windows Job Object attach window, reword the "lock-free observer" and `vn-code` references, and fix the packaged spec links.
