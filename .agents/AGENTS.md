# AGENTS.md — .agents/

This directory holds the repository's shared engineering corpus. It is plain Markdown and Git; no specific tooling is required to read or edit it.

- `knowledge/` — reusable engineering experience and how-to notes distilled from work.
- `specs/` — current-state normative descriptions (layering, boundaries, contracts, paths, commands). One page per topic at `<class>/<topic>.md`; `specs/README.md` indexes them.
- `adr/` — architecture decision records at `{bucket}/{class}/yyyy-mm-dd-topic.md` (see `adr/README.md`).
- `skills/` — optional agent skills authored for this repository.

Results are tracked and shared across clones. Keep plan-like process notes, scratch files, and transient status outside these directories.
