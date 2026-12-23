# Coding Standards

## 1. Scope

### 1.1 Delegate mechanics

Use installed Git and StGit CLIs. Never reproduce their storage, revision, patch, rebase, hook, or conflict semantics.

### 1.2 Explicit intent

Forkctl never infers patch ownership. An operator creates/selects one active patch; capture modes and scope are explicit typed inputs.

### 1.3 Separate data, adapters, and views

Domain/App operations return typed protocol values and errors. Clap and JSON are input adapters; pretty and JSON are output adapters. Domain modules never print, inspect TTY/color/output mode, construct tables, or import renderer crates.

`src/protocol.rs` owns all wire/schema types. `src/cli.rs` owns the one command graph. `src/view.rs`, `src/help.rs`, and `src/layout.rs` own the one visual system. Pretty prose and tables constrain themselves to the detected terminal width, with `COLUMNS` as the non-TTY fallback used by captured output and tests. Generated Markdown remains in Askama templates.

## 2. Dependencies

### 2.1 Runtime isolation

Remote mise tasks declare exact forkctl, Rust, StGit, and optional Lefthook tools. Root `mise.toml` and `rust-toolchain.toml` are the sole sources for toolchain versions, with Lefthook in `mise.dev.toml` for the hooks and in `mise.toml` for the hook test; `[workspace.package].version` is the sole forkctl release source; the verctl Version PR bumps it and rewrites the forkctl pins declared in `.ctl/ver.yaml`. `mise run version:sync` generates every tool pin and lock entry, and `version:check` rejects drift. No Homebrew/global installation or activated language environment is required.

### 2.2 Rust dependencies

Use current stable pinned releases. Add a crate only when it removes more duplicated contract or correctness risk than it adds. Clap, Schemars, usage-lib, completion, and pretty rendering all consume one authoritative command/type graph.

## 3. Safety

### 3.1 Fail closed

Malformed manifests, dirty clean-only operations, scope drift, patch drift, history drift, operation drift, stale leases, and remote policy failures are typed errors. Never print success after a failed prerequisite.

Production code never panics. Both binaries deny `unwrap`, `expect`, `panic!`, `unreachable!`, `todo!`, and `unimplemented!` outside tests; express an invariant with an exhaustive match or a typed error instead.

Failing closed must never disable recovery. When an operation journal exists, operation-scoped commands resolve declared state from the Git-private snapshot rather than refusing to run because tracked files are mid-conflict.

### 3.2 Atomic state

Write tracked and Git-private JSON atomically. Refresh only explicitly selected patch and bookkeeping files. Never stash.

### 3.3 Hook environment

Every production child comes from `process.rs`, clears only repository-local variables reported by `git rev-parse --local-env-vars`, applies an explicit cwd, and preserves transport/auth variables. Long-running operator children (`run_operator`) tee the child's stdout and stderr onto process stderr when pretty output is selected so hooks stream live. JSON and `api call` keep the captured-only path.

### 3.4 No compatibility

The current manifest and local-state contract is `schema: 2`, and the API is protocol version 2. Normal reads accept only the current formats, with no fallback code.

The one migration is `forkctl upgrade` from manifest schema 1, whose `kind` keys schema 2 names `layer`, `type`, and `event`. Its text rewrite lives in `src/manifest_upgrade.rs`, runs only when an operator invokes the command, and leaves with that module.

### 3.5 Publication evidence

Leases and recovery points come from remote evidence, never from convenience. Capture the published tip with `ls-remote`, publish an annotated recovery tag for any tip a rewrite overwrites, and require exact evidence — the reviewed operation lease or the fetched downstream tracking ref — that the rewrite was computed against that exact tip.

### 3.6 Declared checks

A patch may declare commands that must succeed for it to still hold. Globs default to the declaring patch's scope and may reach anywhere: the drift that breaks a long-lived fork is upstream introducing cases the patch never covered, in files it does not own and that may not have existed. Scope governs what a patch may modify; a check only reads.

Exit status is the verdict, so any tool works and forkctl ships no checking tooling, embeds no parser or query language, and never rewrites source. Commands come from `process.rs` with repository-local Git variables cleared, an explicit cwd, and shell-quoted `{files}`; an expansion past the command-length budget is a typed error rather than a truncated command.

A check whose globs match no tracked file is a failure. A command over an empty file list usually succeeds, which would let a rename disarm the check watching it.

Checks observe the applied stack by default or the declaring patch's own commit with `at: patch`. Both stages execute with a disposable clone as cwd and no origin remote, so ordinary relative writes and accidental pushes cannot mutate the operator worktree. Declared commands remain trusted user-level code, not sandboxed hostile input.

A rebase that leaves a surviving patch touching fewer paths records the lost paths as recovery-bound replay history. This evidence proves only that the patch's path set changed across replay; do not attribute the cause to upstream without stronger evidence.

### 3.7 Manifest codecs

Manifest format is orthogonal to the schema. YAML is the default human representation; JSON is equally supported when selected by `.json`. Extension selects parser and writer, writes preserve format, and unknown extensions fail — no byte sniffing or fallback. Strict YAML rejects duplicate keys, merge keys, aliases, multiple documents, ambiguous booleans, inconsistent indentation, and excessive input. Machine-local state and API wire data remain JSON.

## 4. CLI/API discipline

- Modes of one action are flags/typed parameters, not optional subcommands.
- Most long options have deliberate collision-tested shorts; misleading shorts are omitted.
- Every mutation has execute/plan parity and `-n`/`--dry-run`.
- CLI and JSON execute the same handler and return the same typed result.
- JSON stdout is exactly one envelope; pretty errors use stderr.
- Help, Usage spec, completions, and schemas are generated from Clap/Schemars types.
- Stable error codes/details are chosen at domain boundaries, never by parsing arbitrary error strings when a typed classification is available.
- The native `forkctl skill` contract (`src/skill.rs` and `src/skill/topics.rs`) teaches workflow and safety invariants while deferring exact syntax to installed help and `forkctl describe`. Release archives pack `share/skills/forkctl/SKILL.md` via `.config/ver.yaml` and `.config/packslip.toml`, and unit tests validate the contract with `verify_skill()`.

## 5. Verification

Formatting, the workspace lints in `Cargo.toml` (Clippy `all`, `pedantic`, and `cargo`, no `unwrap`/`expect` outside tests, no wildcard enum arms, `#[expect(..., reason)]` instead of `#[allow]`, and `unreachable_pub`) with warnings denied, architecture boundaries, unit tests, CLI/API/schema/help/completion snapshots, and real disposable Git/StGit lifecycle tests must pass.

Tests invoking forkctl from hook context preserve inherited repository-local `GIT_*` variables at process entry. Fixture helper commands must obtain their child processes from the single shared isolated factory in `tests/support`, never from a local `Command::new`, so a real `pre-push` run operates on the disposable repository; forkctl invocations stay unisolated so production contamination cannot be hidden.

Every lifecycle fixture owns a private `HOME`, XDG config/cache/data tree, empty Git global/system configs, empty Git template directory, deterministic identity and commit date, `C` locale, and UTC timezone. These are command-local environment values — tests never mutate the test runner's global environment. Fixture hooks create their own directories and files explicitly; no test relies on host Git templates, aliases, credential helpers, user config, or hooks. Mounted-task tests may reuse the caller's mise installation store solely to resolve the repository's exact pinned tools.

`mise run verify` is the house gate, from ctl-core's shared catalog: the toolchain-pin check, rustfmt `--check` on the formatting nightly, Clippy `-D warnings` with the workspace lints, `check:features`, cargo-nextest, the offline cargo-deny license, ban, and source checks, cargo-machete, and `check:repo`: TOML format, Markdown, spelling, workflow lint, OpenSpec validation, and the version-pin check. `mise run deny:advisories` needs the network and runs in CI. This is a binary crate — there are no rustdoc tests to run. `mise run test` is nextest. `mise run test:isolated` is nextest with one test per process. `mise run deps` is cargo-machete. Lefthook pre-commit checks formatting and scans staged secrets, commit-msg lints the message with committed, and pre-push runs `mise install --locked`, the commit lint, a gitleaks history scan, and qctl's close-from-git; the pull request's CI runs verify. The stable Rust pin lives in `mise.toml` and `rust-toolchain.toml`, which `check:toolchain` keeps equal. Containers are reserved for scenarios requiring a distinct OS, network, daemon, or toolchain image; ordinary Git/StGit lifecycle coverage uses real pinned binaries inside `tempfile` sandboxes.

Every release is tested through direct and mounted mise grammar, real Lefthook, published native binary, fresh-clone recovery hydration, exact lease rejection, protected-branch rejection, and successful atomic publication. Release preparation verifies crates.io publication/auth before GitHub mutation; retries may resume only an exact-target draft, clobber its native asset deterministically, publish the crate only when absent, and expose the release only after both distributions exist.
