# Specs: DSH runtime launch, home, and configuration contract

**Status:** Frozen (2026-09-08)
**Upstream basis:** `deepseek-harness` @ `c389f96bf3a9b6807cb71ed6bdad5849be0df6d8` (`dsh-v0.1.3-alpha.2-133-gc389f96bf3`, 2026-09-08), re-verified line by line on 2026-09-08. Every contract statement below cites `path:line` at that ref.
**Normative language:** `MUST` / `MUST NOT` are contract; `SHOULD` is strong guidance that a deviation must justify. Prose without these words is rationale.

## Scope

Repo-level normative contract for how `deepseek-harness-sdk` resolves, launches, and configures a DSH runtime process. This page is the cross-cutting authority for the launch half of the SDK; it describes the target contract, not a stopgap, and leaves the wire/API surface to [`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md), runtime process ownership to [`dsh-runtime-process-lifecycle.md`](dsh-runtime-process-lifecycle.md), and the crate-level map to [`../architecture/overview.md`](../architecture/overview.md).

## Current state

### 1. Contract summary

The DSH runtime is **the `dsh` CLI booted under a named profile** (`apps/cli/package.json:2,15-17`). There is no separate JSON-RPC agent program: the stdio JSON-RPC server is a plugin row inside the profile bundle (`packages/bundle/sdk-app/cordis.patch.yml:18-19`, `packages/bundle/sdk-minimal/cordis.patch.yml:11-12`).

The crate MUST therefore compose a **launch** (program + ordered argv + child environment) rather than resolve a bare executable. Four contract areas follow: launch grammar (§2), `DSH_HOME` resolution (§3), child environment (§4), and the `Config` / `RunResult` surface (§6). Error semantics are §7; the removal list is §5.

The crate MUST NOT bundle, download, ship, or vend a runtime. Runtime acquisition stays bring-your-own (§8).

**Runtime install prerequisite (re-verified 2026-12-27 at `dsh-v0.4.0-rc.1`; re-verified 2026-12-16 at `dsh-v0.3.0-rc.3`; recorded 2026-12-14 at `dsh-v0.3.0-rc.2`; recorded 2026-12-12 at `dsh-v0.3.0-rc.1`; recorded 2026-12-06 at `dsh-v0.2.3-alpha.4`).** The `dsh` CLI declares its required Node engine range in `apps/cli/package.json` (`engines`, `:190-191`). Bring-your-own therefore means an operator-installed runtime on a Node release inside that range; the crate installs, downloads, and versions nothing itself, and a caller below the bound gets the CLI's own engine failure rather than a crate error.

---

### 2. Launch grammar

### 2.1 Upstream grammar (normative)

`dsh --profile <name> [--patch <path>]... [app args...]`

| Fact | Upstream evidence |
|---|---|
| The launcher's own flags are six at `dsh-v0.2.2-rc.1` (amended 2026-11-06; re-baselined 2026-10-17 from the frozen basis, which recorded four at `apps/cli/src/args.ts:137-140`): `--profile <name>` (`:168`), `--from-default-profile <name>` (`:169`), `--patch <path>` (repeatable, `:170`), `--dump-config` (`:171`), `--dump-config-schema` (`:172`), `--dump-default-config` (`:173`) | `apps/cli/src/args.ts:168-173` at `dsh-v0.2.2-rc.1` |
| `--profile` is **mandatory**; a bare `dsh` prints `error: --profile <name> is required` and does not boot | `apps/cli/src/args.ts:177-179` |
| An empty profile name is rejected (`error: --profile needs a name`) | `apps/cli/src/args.ts:182` |
| The profile names a directory under `$DSH_HOME/profiles` | `apps/cli/src/args.ts:168` (help text) + `packages/boot/app-boot/src/profile.ts:39,390` |
| `--patch` is an ordered overlay applied **after** the profile layer, in argv order | `apps/cli/src/args.ts:26,170`; collector `:76`; empty patch path rejected `:113` |
| Arguments after the launcher's own flags belong to the booted app | `apps/cli/src/args.ts:167` |
| Shipped profile names include `sdk` and `sdk-minimal` | `packages/util/official-bundles/src/bundles.ts:9-26` (`sdk` `:20-22`, `sdk-minimal` `:23-25`) at `dsh-v0.2.2-rc.1`; the frozen `packages/boot/app-boot/src/profile.ts:110-133` citation stays as the `c389f96bf3` record |

The six-flag enumeration is a text refresh, not a contract change (Task 1 report L-1b/D-2): §2.2's crate obligations are unchanged and stay normative — the crate emits only `--profile`/`--patch`, and every §2.2 obligation re-verified PASS at the tag. Re-anchored 2026-11-06 at `dsh-v0.2.2-rc.1`: the flag set is unchanged; the shipped-profile registry moved out of `profile.ts` into `packages/util/official-bundles/src/bundles.ts:9-26` (Task 1 report L-7/F-5), and every other row's lines moved only.

Both reference clients compose exactly this argv:

- Python: `return (*base, "--profile", self.config.profile, *patches)` — `python/sdk/src/deepseek_harness/client.py:486`; patches flattened as `("--patch", <abs>)` pairs at `:481-485`.
- TypeScript: `args: [...dshLaunch.nodeArgs, '--profile', profile, ...patches.flatMap(path => ['--patch', path])]` — `packages/sdk/client/src/launch.ts:143`.

### 2.2 Crate obligations

1. The crate MUST spawn the resolved program with argv whose **first pair is** `--profile`, `<profile>`, followed by one `--patch`, `<path>` pair per configured patch, in the caller's order.
2. `Config::profile` MUST default to `"sdk"` (`python/sdk/src/deepseek_harness/api.py:30`; `packages/sdk/client/src/launch.ts:131`).
3. The crate MUST NOT emit `--dump-config` or `--dump-default-config`; those are diagnostic subcommands that print and exit (`apps/cli/src/args.ts:139-140`).
4. The crate MUST NOT pass application arguments: `DeepSeekHarness::start` drives the JSON-RPC handshake over stdio, and the app-args tail (`apps/cli/src/args.ts:136`) is not part of the SDK contract.
5. Patch paths MUST be resolved to absolute paths before spawn, matching both references (Python `Path(patch).expanduser().resolve()` — `python/sdk/src/deepseek_harness/client.py:483-484`; TS `resolve(callerCwd, path)` — `packages/sdk/client/src/launch.ts:137-140`).
6. An empty `profile` value MUST be rejected locally with a configuration error rather than launched; the runtime rejects it too (`apps/cli/src/args.ts:149`), and a local rejection keeps the failure attributable.

**Rationale.** The old bare-program spawn (`args: []`) is not a valid `dsh` invocation: the child exits 1 before any JSON-RPC frame exists (`apps/cli/src/args.ts:144-146`). A launch that omits `--profile` cannot produce a session.

---

### 3. `DSH_HOME` resolution

### 3.1 Upstream precedence (normative)

`resolveDshHome(configured?, env)` resolves, highest precedence first:

1. an explicit **configured** path, else
2. a **non-empty** `$DSH_HOME` (empty or whitespace-only counts as **unset**), else
3. `~/.dsh`.

The result is normalized to an absolute path with `~` expanded.

Evidence: `packages/util/home-paths/src/index.ts:87-91` (function body: `configured ?? (fromEnv !== undefined && fromEnv.trim().length > 0 ? fromEnv : defaultDshHome())`, then `resolve(expandHomePath(selected))`); constants `DSH_HOME_ENV = 'DSH_HOME'` `:18`, `DSH_HOME_DIR_NAME = '.dsh'` `:12`, default `join(homedir(), '.dsh')` `:62`, expansion `:70-74`, documented precedence `:79-82`.

### 3.2 Crate obligations

1. The crate MUST resolve the harness home as: `Config::dsh_home` → non-empty `DSH_HOME` (first from `Config::env`, then inherited from the parent environment) → `~/.dsh`. It MUST NOT add a fourth rule and MUST NOT invert the order.
2. Blank or whitespace-only `DSH_HOME` MUST be treated as unset, exactly as upstream does (`packages/util/home-paths/src/index.ts:88-89`).
3. The resolved home MUST be an absolute path with `~` expanded before it is written to the child environment.
4. The resolved home MUST be **observable by the caller** through public API. The crate MUST NOT resolve a home silently and write into it without the caller being able to read the value it selected. (This is the AC4 observability requirement; the product rationale is that `~/.dsh` is a real user directory, not a sandbox.)
5. The crate SHOULD create the resolved home directory when it does not exist, so a fresh home boots (`dsh` self-initializes `$DSH_HOME/profiles/<name>` on first use — `packages/boot/app-boot/src/profile.ts:202` at `dsh-v0.2.2-rc.1`, with the template it writes coming from `packages/util/official-bundles/src/bundles.ts:9-26`; the frozen `profile.ts:100,109-133,187` citation stays as the `c389f96bf3` record).

### 3.3 Deliberate divergence from the Python SDK

Python **refuses** to fall back:

- `dsh_home` set but blank → `ValueError("HarnessConfig requires a non-empty dsh_home")` — `python/sdk/src/deepseek_harness/client.py:471-473`.
- `dsh_home` unset and `DSH_HOME` blank → `ValueError("HarnessConfig requires an explicit dsh_home or non-empty DSH_HOME; the Python SDK never uses ~/.dsh implicitly")` — `python/sdk/src/deepseek_harness/client.py:475-479`.

TypeScript does **not** refuse: `dshHome` is optional and `undefined` injects no `DSH_HOME` at all, leaving the runtime to apply its own `~/.dsh` default (`packages/sdk/client/src/launch.ts:140,148`; documented as optional at `packages/sdk/client/src/types.ts:31-32`).

**Decision (locked).** The crate follows the **runtime's** precedence and therefore behaves like TypeScript, not Python: it resolves `~/.dsh` instead of raising. Rationale: `~/.dsh` is the runtime's own documented default (`packages/util/home-paths/src/index.ts:79-82`), and requiring an explicit home would be a divergence *from the runtime contract* that the crate exists to mirror. The real defect the Python refusal guards against is **silence**, which obligation §3.2.4 (observability) addresses instead.

**This divergence is normative and MUST be documented**, never implied: in this spec, in both READMEs, and in the changelog fragment (AC5/AC7). A future contributor MUST NOT "fix" the crate back to Python's refusal without a superseding spec decision.

---

### 4. Child environment

### 4.1 Keys the crate writes

The crate MUST write exactly these keys into the runtime child environment:

| Key | When | Value |
|---|---|---|
| `DSH_HOME` | always (a home always resolves, §3) | the resolved absolute home |
| every entry of `Config::env` | when the caller supplies them | verbatim |
| `DEEPSEEK_BASE_URL` | when `Config::base_url` is set | the configured URL |
| `DEEPSEEK_API_KEY` | when `Config::api_key` is set | the configured key |

`DEEPSEEK_API_KEY` / `DEEPSEEK_BASE_URL` remain supported because the runtime still reads them; Python injects them from `base_url` / `api_key` the same way (`python/sdk/src/deepseek_harness/api.py:71-74` at `dsh-v0.2.1-rc.1`).

**Upstream credential precedence — report-derived, not verified (recorded 2026-10-17).** The upstream upgrade report for `dsh-v0.2.0-rc.2 → dsh-v0.2.1-alpha.5` records a precedence inversion in `packages/credentials/credentials-local/src/index.ts`: a stored `$DSH_HOME/.credentials.yaml` `refs` entry now outranks the launch environment, with the full order **stored `refs` > launch environment > `$cwd/.env` > `$DSH_HOME/.env`** (`tmp/0.2.0rc2-to-0.2.1alpha5/UPGRADE-ADAPTATION.md` §4 CHANGED, an upstream-tree recon note; the file's own header comment at the tag states the same order, `packages/credentials/credentials-local/src/index.ts:1-12`). No runtime behaviour was verified for this contract. The crate keeps writing exactly the four keys above; no crate obligation changes. It is unknown whether stored refs override an explicitly injected `DEEPSEEK_API_KEY` — not verified; the interaction is recorded here as an open question and a risk, never as an assertion of either outcome.

Precedence on collision: the caller's `Config::env` wins over the crate-injected `DSH_HOME`, matching today's documented override rule and Python's `env.update(self.config.env)` ordering (`python/sdk/src/deepseek_harness/client.py:75-77`).

### 4.2 The three keys the crate MUST NEVER write

`DSH_CORDIS_CONFIG`, `DSH_SESSION_ROOT`, and `DSH_CWD` MUST NOT be written into the child environment under any configuration.

Evidence that no reader exists upstream at `c389f96bf3`:

- The bundled default `cordis.yml` that consumed `DSH_CORDIS_CONFIG` was deleted (`python/sdk-runtime/README.md:15`; `be7b064504` deleted the file), and `DSH_CORDIS_CONFIG` survives at HEAD only inside Python's own removal assertions (`python/sdk/tests/test_client.py:876`).
- Sessions now live under `$DSH_HOME/sessions` (`packages/bundle/base/cordis.patch.yml:110-113` — `root: !!js dshHomePath('sessions')`), not under `DSH_SESSION_ROOT`.
- The workspace cwd reaches the runtime through `initialize.cwd` (`packages/sdk/protocol/src/types.ts:18`, consumed at `packages/sdk/server/src/server.ts:235,253,590` at `dsh-v0.2.2-rc.1` — resolve, store, then record on each created session's `meta.cwd`), not through `DSH_CWD`. Citation corrected 2026-10-17 (Task 1 report L-6b/D-3) and re-anchored 2026-11-06 (Task 1 report L-16): the shipped `sdk-app` profile no longer declares a `{{cwd}}` persona — `packages/bundle/sdk-app/cordis.patch.yml:5-6` at the tag carries `{{model}}` only. The normative no-reader claim of this section is unaffected, and its grep re-ran green at the tag.
- Python removed all three writes in `56e038b2e3`; `python/sdk/tests/test_client.py:116-118` pins their absence.

Writing them is not merely useless — it is misleading: the old code made `Config::session_root` *appear* to control where sessions land while they in fact landed under `~/.dsh`.

---

### 5. Removal list (each item with its replacement)

Every item below MUST be removed with **no alias, no `#[deprecated]` shim, no `Option` fallback** (repo rule: remove obsolete paths). Each MUST appear in the spec, both READMEs, and the changelog fragment with the replacement named on the same line (AC5). The list is fixed here and MUST NOT drift between plans.

| Removed item | Location at v0.1 | Replacement | Why |
|---|---|---|---|
| `Config::session_root` | `src/runtime.rs:103-104` | `Config::dsh_home` | sessions live under `$DSH_HOME/sessions` (`packages/bundle/base/cordis.patch.yml:110-113`) |
| `Config::cordis_config` | `src/runtime.rs:96-98` | the profile tree (`Config::profile` + `Config::patches`) | no config file is passed to the runtime; the profile composes the tree (`packages/boot/app-boot/src/profile.ts:110-133`) |
| the `DSH_CORDIS_CONFIG` injection | `src/runtime.rs:309-338` | the profile tree | no reader upstream (§4.2) |
| the `DSH_SESSION_ROOT` injection | `src/runtime.rs:305-308` | `Config::dsh_home` | no reader upstream (§4.2) |
| the `DSH_CWD` injection | `src/runtime.rs:301-304` | `Config::cwd` (sent as `initialize.cwd`) | no reader upstream (§4.2) |
| `Config::launch_args_override` | `src/runtime.rs:93-95` | `Config::dsh_bin` + `Config::profile` + `Config::patches` | the launch is now composed from typed fields, not an opaque argv |
| `Config::runtime_bin` | `src/runtime.rs:91-92` | `Config::dsh_bin` (rename) | Python/TS name the field `dsh_bin` (`python/sdk/src/deepseek_harness/api.py:29`; `packages/sdk/client/src/launch.ts:131`) |
| `RunResult::session_root` | `src/api.rs:376-378` | dropped — no replacement | upstream removed it and asserts its absence (`python/sdk/src/deepseek_harness/api.py:40-46`; `python/sdk/tests/test_client.py:880`) |
| `assets/cordis.yml` | `assets/cordis.yml` | the profile bundle | it mounts `@deepseek-ai/dsh-agent-spine-demo`, deleted upstream (`244de7c18a`) |
| `DEFAULT_CORDIS_YML` | `src/runtime.rs:36-37` | the profile bundle | it embeds the file above |
| `bundled_default_config_path` | `src/runtime.rs:362-384` | the profile bundle | its whole purpose was the deleted injection channel |
| the `assets/cordis.yml` entry in `Cargo.toml [package] include` | `Cargo.toml:22` | — | the file no longer exists |

**Not on this list — explicitly preserved:** `DSH_RUNTIME_BIN`. It remains the crate's runtime-path override after the rename, in today's resolution order `Config::dsh_bin` → non-empty `DSH_RUNTIME_BIN` → `Error::RuntimeNotFound`, with empty counting as absent (AC10). It is a supported product surface, **not** a compatibility shim for a removed field, and MUST NOT be deleted as dead code.

---

### 6. Public surface

### 6.1 `Config` field set

The crate MUST expose exactly these `Config` fields (Python-parity naming, `python/sdk/src/deepseek_harness/api.py:14-37`; TS mirror `packages/sdk/client/src/types.ts:23-53`):

| Field | Type | Default | Source / note |
|---|---|---|---|
| `provider` | `String` | `"deepseek-official"` | `python/sdk/src/deepseek_harness/api.py:21` |
| `model` | `String` | `"deepseek-v4-flash"` | `python/sdk/src/deepseek_harness/api.py:22` |
| `reasoning_effort` | `Option<String>` | `None` | `python/sdk/src/deepseek_harness/api.py:24`; wire rule in `dsh-sdk-wire-parity-surface.md` §6 |
| `max_tokens` | `Option<u32>` | `None` | `python/sdk/src/deepseek_harness/api.py:25` |
| `cwd` | `Option<PathBuf>` | `None` → process cwd | sent as `initialize.cwd` (`packages/sdk/protocol/src/types.ts:17-18`) |
| `runtime_cwd` | `Option<PathBuf>` | `None` → `cwd` | subprocess cwd (`python/sdk/src/deepseek_harness/api.py:28,68`) |
| `dsh_bin` | `Option<String>` | `None` | `python/sdk/src/deepseek_harness/api.py:29` |
| `profile` | `String` | `"sdk"` | `python/sdk/src/deepseek_harness/api.py:30` |
| `patches` | `Vec<PathBuf>` | empty | `python/sdk/src/deepseek_harness/api.py:31` |
| `dsh_home` | `Option<PathBuf>` | `None` | `python/sdk/src/deepseek_harness/api.py:32`; resolution §3 |
| `env` | `Option<HashMap<String, String>>` | `None` | `python/sdk/src/deepseek_harness/api.py:33` |
| `initialize_timeout` | `Option<Duration>` | `Some(30 s)` | `python/sdk/src/deepseek_harness/api.py:33` (`initialize_timeout_seconds: float = 30.0`) |
| `request_timeout` | `Option<Duration>` | `None` (unbounded) | `python/sdk/src/deepseek_harness/api.py:34` |
| `timeouts` | `ClientTimeouts` | close-ladder defaults (1 s / 6 s / 3 s) | `python/sdk/src/deepseek_harness/api.py:35` (`shutdown_timeout_seconds: float or None = 1.0`) |
| `base_url` | `Option<String>` | `None` | `python/sdk/src/deepseek_harness/api.py:36` |
| `api_key` | `Option<String>` | `None` | `python/sdk/src/deepseek_harness/api.py:37` |

Removed relative to v0.1: `session_root`, `cordis_config`, `launch_args_override`, `runtime_bin` (renamed). See §5.

**Additive upstream options (recorded 2026-11-06 at `dsh-v0.2.2-rc.1`), not crate fields.** Python's config gained two optional fields — `on_user_question` (`python/sdk/src/deepseek_harness/api.py:40`) and `approval_requests` (`:41`) — and the TypeScript mirror gained `onUserQuestion?` plus `reasoningEffort?`/`maxTokens?`/`approvalRequests?` (`packages/sdk/client/src/types.ts:26,66,68,70`). `on_user_question`/`onUserQuestion` and `approval_requests`/`approvalRequests` gate surfaces this crate deliberately does not wrap (`dsh-sdk-wire-parity-surface.md` §6.1/§8); `reasoningEffort`/`maxTokens` are already supported through the crate's own `initialize` fields (§6.1 above). Either way the field set above stays exact and no crate obligation changes.

### 6.2 `RunResult` field set

`RunResult` MUST have exactly the five Python fields (`python/sdk/src/deepseek_harness/api.py:44-53` at `dsh-v0.2.2-rc.1`):

| Field | Type | Meaning |
|---|---|---|
| `session_id` | `String` | the SDK session the turn ran on |
| `final_response` | `String` | last root `assistant/message` text (Python algorithm, `python/sdk/src/deepseek_harness/api.py:298-315`) |
| `finish_reason` | `Option<String>` | last root `turn/end` `data.reason.kind` (Python algorithm, `python/sdk/src/deepseek_harness/api.py:318-334`) |
| `events` | `Vec<Value>` | root-session `session.event` payloads, transport order |
| `notifications` | `Vec<Notification>` | every tree notification, transport order |

`session_root` MUST NOT be present. `finish_reason` MUST be present, and the crate's alignment baseline is Python (root `AGENTS.md`-level direction; roadmap § Direction). **Amended 2026-11-06 (`dsh-v0.2.2-rc.1`):** TypeScript's `RunResult` now also carries `finishReason: string | null` (`packages/sdk/client/src/types.ts:74-85`, field `:80`), so `finish_reason` is no longer a crate-vs-TypeScript difference; the rule is unchanged and still follows Python (`dsh-sdk-wire-parity-surface.md` §6.2, F-3).

---

### 7. Error semantics

The crate MUST keep its existing typed taxonomy (`src/error.rs:8-55`) and map launch/config failures as follows:

| Condition | Error |
|---|---|
| no `dsh_bin`, no non-empty `DSH_RUNTIME_BIN` | `Error::RuntimeNotFound` |
| `profile` empty | configuration error before spawn (reject locally) |
| program spawn / stdio failure | `Error::Io` |
| child exits or closes stdio before/while a request is outstanding | `Error::TransportClosed` with exit status and stderr tail diagnostics |
| `initialize` exceeds `initialize_timeout` | `Error::RequestTimeout { method: "initialize", .. }` |
| `serverInfo.name` is not exactly `deepseek-harness-sdk-runtime` | `Error::SdkProtocol` (strict equality is a deliberate, documented divergence — see `dsh-sdk-wire-parity-surface.md` §7) |
| runtime returns a JSON-RPC error | `Error::JsonRpc { code, message, data }` |

`initialize` MUST be bounded by `initialize_timeout` and only the handshake; the activity interval keeps using `request_timeout` (Python parity: `initialize_timeout_seconds` vs `request_timeout_seconds`, `python/sdk/src/deepseek_harness/api.py:33-34`, applied at `python/sdk/src/deepseek_harness/client.py:152-157`). The `RequestTimeout` payload SHOULD name the selected profile so a wedged handshake is diagnosable (Python appends `selected dsh profile {profile!r}` — `python/sdk/src/deepseek_harness/client.py:158-160`).

---

### 8. Durable roadmap interaction (deferred scope)

This section records the long-term contract interaction with the **deferred** roadmap item `runtime-bin-delivery`. It is normative for what this spec permits later; it is **not** in scope for this spec's current obligations.

- The launch model locked here (program + `--profile` + ordered `--patch` + resolved `DSH_HOME`) is the model schemes **B** (companion crate embedding a prebuilt runtime) and **C** (first-run download from GitHub Releases) MUST build on. Neither scheme may introduce a second launch grammar; both MUST populate `Config::dsh_bin` (or resolve the program internally) and leave argv composition unchanged.
- `DSH_RUNTIME_BIN` (AC10) remains the env override for the acquisition scheme **A** in use today. Scheme B/C MUST keep it working and MUST NOT repurpose it as a cache path.
- `Error::RuntimeNotFound` stays reserved for "no runtime could be resolved": under scheme B/C it is emitted only for an unsupported OS/arch or a failed artifact fetch, never for a normal launch failure.
- The scheme choice (B **or** C, never both), the platform matrix, and the done definition are deferred scope and must be locked before implementation.
- Until that trigger fires, the crate MUST NOT bundle, download, or ship a runtime (§1), and MUST NOT document acquisition as delivered.

---

## Invariants

- The runtime is the `dsh` CLI booted under a named profile; the crate composes argv (`--profile <name>` plus ordered `--patch` pairs) and child environment, never a bare program (§2).
- `DSH_HOME` resolves `Config::dsh_home` → non-empty `DSH_HOME` → `~/.dsh`; the resolved path is absolute with `~` expanded (§3).
- `DSH_CORDIS_CONFIG`, `DSH_SESSION_ROOT`, and `DSH_CWD` are never written into the child environment (§4).
- Every identifier in the removal list (§5) stays removed unless its replacement is named; `DSH_RUNTIME_BIN` remains a supported override (§5, §8).
- The `Config` / `RunResult` field sets and error semantics follow §6 and §7; the crate never bundles, downloads, ships, or vendors a runtime (§1, §8).

## Where it lives

- Implementation: `src/runtime.rs`, `src/api.rs`, `src/client/core.rs`, `src/lib.rs`.
- Tests: `tests/real_runtime.rs`, `tests/client_lifecycle.rs`, `tests/fixtures/`.
- Sibling specs: [`../api/dsh-sdk-wire-parity-surface.md`](../api/dsh-sdk-wire-parity-surface.md), [`dsh-runtime-process-lifecycle.md`](dsh-runtime-process-lifecycle.md), [`../architecture/overview.md`](../architecture/overview.md).

## Change obligations

Any change to launch grammar, `DSH_HOME` resolution, child environment, the removal list, the `Config` / `RunResult` surface, or error semantics MUST update this spec in the same change. Upstream drift is handled through the verification obligations and citation index below.

### 9. Verification obligations

A change to this contract MUST be verifiable by:

1. **Unit tests** over argv composition (default `["--profile","sdk"]`, ordered `--patch` pairs) and over the child env (contains `DSH_HOME`, contains none of the three forbidden keys).
2. **Unit tests** over the home-resolution matrix: explicit wins → inherited non-empty → blank falls through → nothing resolves `~/.dsh`; resolved path absolute with `~` expanded; resolution driven by an injected env map so tests never touch a real home.
3. **A public accessor** returning the resolved home, asserted absolute (§3.2.4).
4. **A keyless handshake** against a real `dsh`: `start()` completes `initialize` and `close()` reaps the child, with no API key.
5. **A removal grep**: for every identifier in §5, `grep -n "<identifier>" .agents/specs/*/*.md README.md README.zh.md .changes/unreleased/*.md` returns at least one hit on a line that names the replacement.

---

### 10. Citation index (upstream @ `c389f96bf3`)

| Path | Lines used |
|---|---|
| `apps/cli/src/args.ts` | 129-136, 137-140, 144-146, 148-149, 24-25, 58-61, 91 |
| `apps/cli/package.json` | 2, 15-17 |
| `packages/util/home-paths/src/index.ts` | 12, 18, 62, 70-74, 79-82, 87-91 |
| `packages/boot/app-boot/src/profile.ts` | 100, 109-133, 187 |
| `packages/bundle/base/cordis.patch.yml` | 110-113 |
| `packages/bundle/sdk-app/cordis.patch.yml` | 5, 18-19 |
| `packages/bundle/sdk-minimal/cordis.patch.yml` | 11-12 |
| `packages/sdk/protocol/src/types.ts` | 16-33 |
| `packages/sdk/client/src/launch.ts` | 131, 137-140, 143, 148 |
| `packages/sdk/client/src/types.ts` | 23-53, 69-79 |
| `python/sdk/src/deepseek_harness/api.py` | 14-37, 40-46, 70-73, 211-228, 231-248 |
| `python/sdk/src/deepseek_harness/client.py` | 75-77, 152-160, 471-479, 481-486 |
| `python/sdk/tests/test_client.py` | 116-118, 876, 880 |
| `python/sdk-runtime/README.md` | 15 |

Rust-side paths (`src/runtime.rs`, `src/api.rs`, `src/error.rs`, `Cargo.toml`, `assets/cordis.yml`) are cited at the v0.1 tree and are the *removal* targets, not the contract source.

Re-baseline citations (upstream @ `dsh-v0.2.1-rc.1` = `1600d8a1e140dcde43a1a0941940a0480712c011`, recorded 2026-10-17 — the §2.1/§4.1/§4.2 amendments above; the frozen table stays as history):

| Path | Lines used |
|---|---|
| `apps/cli/src/args.ts` | 26-27, 113, 167-173, 177-179, 182 |
| `packages/credentials/credentials-local/src/index.ts` | 1-12 (header comment; §4.1's precedence fact stays report-derived, not verified) |
| `packages/bundle/sdk-app/cordis.patch.yml` | 5-6, 17-18 |
| `packages/sdk/server/src/server.ts` | 164, 182-183 |
| `python/sdk/src/deepseek_harness/api.py` | 71-74 |

Re-verification rule: if upstream advances past `dsh-v0.2.1-rc.1`, re-run the greps in §2.1, §3.1, and §4.2 against the new ref before restating any line here. A moved line number is not a contract change; a changed rule is. Re-baselined 2026-10-17 at `dsh-v0.2.1-rc.1` (`1600d8a1e1`): every §10 inventory row re-ran at the tag (Task 1 report §B, rows L-1a…L-14 — 14 PASS / 2 FAIL; both FAILs are the stale citations corrected above by the §2.1 and §4.2 amendments, not changed crate obligations). Re-verified rows at the tag: `apps/cli/src/args.ts` (flags `:168-173`; `--profile` mandatory `:177-179`; empty name rejected `:182`; ordered repeatable `--patch` `:170,26-27`; empty patch path rejected `:113`; app-args tail `:167`); `apps/cli/package.json:2,14-16`; `packages/util/home-paths/src/index.ts` (`:12`, `:18` exact; default `:71`; `~` expansion `:87-89`; resolution body `:108-109`; documented precedence `:127-131`); `packages/boot/app-boot/src/profile.ts` (`sdk` `:190`; `sdk-minimal` `:192-193`; first-use self-init `:266`); `packages/bundle/base/cordis.patch.yml:141`; `packages/bundle/sdk-app/cordis.patch.yml:17-18`; `packages/bundle/sdk-minimal/cordis.patch.yml:11-12`; `packages/sdk/protocol/src/types.ts:16-33`; `packages/sdk/client/src/launch.ts` (`:143`, `:148` exact; `sdk` default `:132`; patch resolution `:136-140`); `packages/sdk/client/src/types.ts:24-80`; `python/sdk/src/deepseek_harness/api.py` (`:14-37`; `RunResult` `:41-45`; key injection `:71-74`); `python/sdk/src/deepseek_harness/client.py` (`:60` exact; `env.update` `:77-78`; home refusals `:497-504`; argv `:506-512`); `python/sdk/tests/test_client.py:30-32,210-212,983`; `python/sdk-runtime/README.md:41`; and the §4.2 no-reader grep (`DSH_CORDIS_CONFIG` / `DSH_SESSION_ROOT` / `DSH_CWD` — every hit inside Python's own removal assertions). No row stays un-rerun at the older ref: all rows re-ran; body sections not amended above keep their frozen `c389f96bf3` citations, whose rules re-verified with moved line numbers only.

Re-baseline citations (upstream @ `dsh-v0.2.2-rc.1` = `66491b05e3f05ad35bcdd4f6cd7ed26041d9e3db`, 2026-11-04; recorded 2026-11-06 — the §1/§2.1/§3.2.5/§4.2/§6.1/§6.2 amendments above; the frozen and `dsh-v0.2.1-rc.1` tables stay as history):

| Path | Lines used |
|---|---|
| `apps/cli/src/args.ts` | 24-27, 76, 113, 155-167, 168-173, 177-179, 182 |
| `apps/cli/package.json` | 2, 4, 14-16, 178-179 |
| `packages/util/official-bundles/src/bundles.ts` | 9-26 |
| `packages/boot/app-boot/src/profile.ts` | 39, 171, 202, 390 |
| `packages/util/home-paths/src/index.ts` | 12, 18, 70-71, 87, 108-109, 127-136 |
| `packages/credentials/credentials-local/src/index.ts` | 1-14 (header comment; §4.1's precedence fact stays report-derived, not verified) |
| `packages/bundle/base/cordis.patch.yml` | 138-141, 497-505 |
| `packages/bundle/sdk-app/cordis.patch.yml` | 5-6, 17-19 |
| `packages/bundle/sdk-minimal/cordis.patch.yml` | 11-12 |
| `packages/sdk/server/src/server.ts` | 235, 253, 590 |
| `packages/sdk/protocol/src/types.ts` | 18-33 |
| `packages/sdk/client/src/types.ts` | 24-55, 58-71, 74-85 |
| `packages/sdk/client/src/launch.ts` | 132, 136-140, 143, 148 |
| `python/sdk/src/deepseek_harness/api.py` | 14-41, 44-53, 125-127, 298-315, 318-334 |
| `python/sdk/src/deepseek_harness/client.py` | 87, 180-199, 601-616 |
| `python/sdk/tests/test_client.py` | 30-32, 211-213, 968, 990, 994 |

Re-verification rule (re-anchored 2026-11-06): if upstream advances past `dsh-v0.2.2-rc.1`, re-run the greps in §2.1, §3.1, §4.1, §4.2, and §6 against the new ref before restating any line here. A moved line number is not a contract change; a changed rule is. Re-baselined 2026-11-06 at `dsh-v0.2.2-rc.1` (`66491b05e3`): **22 launch rows — 20 PASS / 2 FAIL (moved)** (Task 1 report §2), both failures being citation moves already corrected above — the shipped-profile registry (L-7/F-5) and the `initialize.cwd` consumption (L-16) — not changed crate obligations. Re-verified rows at the tag: `apps/cli/src/args.ts` (flags `:168-173`; `--profile` mandatory `:177-179`; empty name rejected `:182`; ordered repeatable `--patch` `:26,76,170`; empty patch path rejected `:113`; app-args tail `:167`); `apps/cli/package.json:2,4,14-16` with its engines floor at `:178-179`; `packages/util/official-bundles/src/bundles.ts:9-26`; `packages/boot/app-boot/src/profile.ts` (`PROFILES_DIR` `:39`, first-use self-init `:202`, `profilesDir` `:390`); `packages/util/home-paths/src/index.ts` (`:12` and `:18` exact; default `:70-71`; `~` expansion `:87`; resolution body `:108-109`; documented precedence `:127-136`); `packages/bundle/base/cordis.patch.yml` (`sessions` root `:138-141`; executor rows `:497-505`); `packages/bundle/sdk-app/cordis.patch.yml:5-6,17-19`; `packages/bundle/sdk-minimal/cordis.patch.yml:11-12`; `packages/sdk/server/src/server.ts:235,253,590`; `python/sdk/src/deepseek_harness/client.py:87,601-616`; `python/sdk/tests/test_client.py:30-32,211-213,968,990,994`; and the §4.2 no-reader grep (every hit inside Python's own removal assertions). Body sections not amended above keep their frozen `c389f96bf3` citations, whose rules re-verified with moved line numbers only.

**Re-baselined 2026-12-06 at `dsh-v0.2.3-alpha.4` (`da0d984253`, 2026-12-05).** The launch contract is unchanged: the six launcher flags are still `--profile`, `--from-default-profile`, repeatable `--patch`, `--dump-config`, `--dump-config-schema`, and `--dump-default-config` (`apps/cli/src/args.ts:178-183`); the `sdk` and `sdk-minimal` templates still ship (`packages/util/official-bundles/src/bundles.ts:20-25`); sessions still live under `$DSH_HOME/sessions` (`packages/bundle/base/cordis.patch.yml:143-145`); and `initialize.cwd` is still the workspace channel (`packages/sdk/server/src/server.ts:298,327`). The only rule change is the Node floor, amended above. The S19/executor row inventory moved with the ToolRegistry rewrite, but the crate launches profiles by name and never names a tool row, so no crate obligation changes.

**Re-baselined 2026-12-12 at `dsh-v0.3.0-rc.1` (`bb6cdc3826`, 2026-12-12).** The launcher contract is unchanged: `apps/cli/src/**` is byte-identical to `dsh-v0.2.3-alpha.4`, so the six flags, the mandatory `--profile`, and the ordered `--patch` overlay all stand. The shipped roster still carries `sdk` and `sdk-minimal` (`packages/util/official-bundles/src/bundles.ts:20-28`), and the new `sdk-preset` entry (`:23-25`) is additive with no crate obligation naming it. Sessions still live under `$DSH_HOME/sessions` (`packages/bundle/base/cordis.patch.yml:145`), `initialize.cwd` is still the workspace channel (`packages/sdk/server/src/server.ts:300,329`), and the Node floor is unchanged (`apps/cli/package.json:195-196`).

**Re-baselined 2026-12-14 at `dsh-v0.3.0-rc.2` (`3c8592f541`, 2026-12-14).** The launcher contract is unchanged: `apps/cli/src/**` is byte-identical to `dsh-v0.3.0-rc.1`, so the six flags, the mandatory `--profile`, and the ordered `--patch` overlay all stand. The shipped roster still carries `sdk` (`packages/util/official-bundles/src/bundles.ts:20-22`), `sdk-preset` (`:23-25`), and `sdk-minimal` (`:26-28`); the new `cua-mcp` entry (`:29-31`) is additive with no crate obligation naming it. Sessions still live under `$DSH_HOME/sessions` (`packages/bundle/base/cordis.patch.yml:145`), `initialize.cwd` is still the workspace channel (`packages/sdk/server/src/server.ts:300,329`), and the Node floor is unchanged (`apps/cli/package.json:194-195`).

**Re-baselined 2026-12-16 at `dsh-v0.3.0-rc.3` (`181d6850ad`, 2026-12-16).** The launcher contract is unchanged: `apps/cli/src/**` is byte-identical to `dsh-v0.3.0-rc.2` (only the CLI `package.json` version line moved), so the six flags, the mandatory `--profile`, and the ordered `--patch` overlay all stand. The shipped roster still carries `sdk` (`packages/util/official-bundles/src/bundles.ts:20-22`), `sdk-preset` (`:23-25`), `sdk-minimal` (`:26-28`), and `cua-mcp` (`:29-31`); no profile change and no crate obligation names the newer entries. Sessions still live under `$DSH_HOME/sessions` (`packages/bundle/base/cordis.patch.yml:145`), `initialize.cwd` is still the workspace channel (`packages/sdk/server/src/server.ts:300,329`), and the Node floor is unchanged (`apps/cli/package.json:194-195`).

**Re-baselined 2026-12-27 at `dsh-v0.4.0-rc.1` (`a27af8b272`, 2026-12-27).** The launcher contract is unchanged. `apps/cli/src` is no longer byte-identical to the prior tag (the `args.ts` header comment was shortened, `plugin.ts` and `profile-boot.ts` gained type-only/telemetry plumbing changes), but the six flags still stand (`apps/cli/src/args.ts:168-173`), `--profile` is still mandatory (`:177-179`, error at `:179`), an empty profile name is still rejected (`:182`), and arguments after the launcher's own flags still belong to the booted app (`:167`). The shipped roster still carries `sdk` (`packages/util/official-bundles/src/bundles.ts:20-22`), `sdk-preset` (`:23-25`), `sdk-minimal` (`:26-28`), and `cua-mcp` (`:29-31`), plus the additive `acp`/`web`/`headless` entries (`:11-19`); no crate obligation names any newer entry. Sessions still live under `$DSH_HOME/sessions` (`packages/bundle/base/cordis.patch.yml:157`), `initialize.cwd` is still the workspace channel (`packages/sdk/server/src/server.ts:300,329`), and the Node floor is unchanged (`apps/cli/package.json:190-191`). A moved line number or a comment/type-only edit is not a contract change.
