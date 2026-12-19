# AGENTS.md — dsh-rust-sdk

## Repository

Rust SDK for DSH (DeepSeek Harness). Builds with Cargo (`cargo build` / `cargo test`); formatting via `cargo fmt`, linting via `cargo clippy`.

## Source Priority

1. Current user instruction
2. This file (repo-level durable constraints only)
3. `.agents/AGENTS.md` (shared engineering corpus conventions: knowledge, specs, ADRs)
4. `mstar-*` skills (harness process rules; `mstar-harness-core` is the entry)

## Boundaries

- Rust SDK only — no unrelated languages/toolchains in this repo.
- Public API must be `rustdoc`-documented; breaking changes require a spec/ADR in `.agents/specs/` or `.agents/adr/` (see `.agents/AGENTS.md`).
- Keep `docs/` for human-facing docs; specs (`.agents/specs/`), ADRs (`.agents/adr/`), and knowledge (`.agents/knowledge/`) belong in the tracked corpus; process rows belong in `.mstar/` (see `.agents/AGENTS.md`).

## Build & Test (interface)

- `cargo build` — compiles the workspace.
- `cargo test` — runs the suite (default before merge).
- `cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` — style/lint gates.
- Toolchain: `rust-toolchain.toml` pins `channel = "stable"`, `profile = "minimal"`; MSRV statement is "current stable".
- CI (`.github/workflows/ci.yml`): same gates on `pull_request` and `push` to `main` / `iteration/**`; pinned action SHAs, per-ref concurrency, rust-cache; `changelog fragment` job requires PRs to touch `.changes/unreleased/` (see Changelog fragments).

## Git & Branch Policy

- Default working style: feature branches off `main` + PR; no direct pushes to `main` (repo rule "Changes must be made through a pull request"). Small doc/toolchain chores may go direct on owner instruction.
- Branch/worktree alignment and QC checkout rules: `mstar-branch-worktree` skill; execution state SSOT: `.mstar/store.db` (see `.agents/AGENTS.md`).
- Never commit `store.db`, `plans/`, `iterations/`, `sdd/`, `workflows/`, `notes/`, or other `.mstar/` process artifacts (process-local, gitignored). Cross-clone durable content belongs in `.agents/knowledge/`, `.agents/specs/`, `.agents/adr/`, or this file.

## Changelog fragments (release discipline)

- Every PR that changes user-visible behavior ships a changelog fragment in the same PR: `.changes/unreleased/<slug>.md` with optional frontmatter `category:` (`Added` / `Changed` / `Fixed` / `Deprecated` / `Removed` / `Security`) and at least one English `- ` bullet. Format SSOT: `docs/release.md`.
- CI enforces this on PRs: the `changelog fragment` job fails when the PR diff does not touch `.changes/unreleased/`. Release-prep output is exempt — recognized by **either** a `release/*` head branch **or** a PR diff that contains Release-prep artifacts (changes confined to `.changes/` + `CHANGELOG.md` + `Cargo.toml` + `Cargo.lock`).
- Never hand-edit `CHANGELOG.md`; it is assembled from fragments by `cargo xtask release-prepare` during Release prep.

## Bilingual README rule

- `README.md` (English) and `README.zh.md` (Chinese) are a **parity pair**: same sections, same order, same facts, equal authority. Never edit one without bringing the other along in the same change.
- `README.i18n.yaml` records the git blob hash of each side at the last confirmed-consistent state. After editing either side, update the other, then re-record: `git hash-object README.md` / `git hash-object README.zh.md`.
- Head-of-file language switcher on both sides: EN `English | [中文](README.zh.md)`; ZH `[English](README.md) | 中文`.
- Upstream DSH references only via `https://github.com/deepseek-ai/deepseek-harness` (citation rule); no local filesystem paths in either README.

## Escalation

- Ambiguous acceptance, conflicting review verdicts, repeated failures, or non-converging root cause → escalate to `project-manager` with status, options, and recommended path.
