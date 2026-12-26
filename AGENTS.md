# Forkctl Development Guide

Forkctl is a Rust policy CLI for explicit audited StGit downstream patch stacks.

## Architecture

- Delegate repository and patch mechanics to installed `git` and `stg`; never reproduce either model.
- `src/cli.rs` is the Clap adapter and sole command/parameter grammar.
- `src/protocol.rs` is the versioned Serde/Schemars request/result/notice/error/schema contract.
- `src/app/` owns typed repository operations and never prints or chooses a view.
- `src/presentation.rs` maps the versioned protocol onto ctl-core semantic documents. ctl-core alone owns help, pretty/JSON/colorless rendering, streams, terminal width, styling, and tables.
- `src/app/github.rs` owns native GitHub REST and Smart HTTP transport through `ctl-core`'s `ctl-git` and `ctl-forge` crates (`init` branch bootstrap + default-branch update, `publish --propose`, and `publish --promote <pr-url>`). No `gh` binary is invoked at runtime; tokens resolve in order `GITHUB_TOKEN`, `GH_TOKEN`, `--github-token-cmd` (`FORKCTL_GITHUB_TOKEN_CMD`, cached per command string with a 5-minute default TTL overridable via `FORKCTL_GITHUB_TOKEN_CMD_TTL`), with `--github-host` (`FORKCTL_GITHUB_HOST`) allowlisting enterprise hosts and `--no-set-default-branch` (`FORKCTL_NO_SET_DEFAULT_BRANCH`) opting out of default-branch updates.
- `src/process.rs` is the only production child-process factory and clears Git repository-local hook variables for explicit cwd execution. `run_operator` tees long-running children (publication `git push` / hooks) to stderr in pretty mode; JSON stays captured.
- Git-private active/operation state lives under `$(git rev-parse --git-path forkctl/)`.
- The tracked manifest defaults to `patches/fork.yaml`; `.yaml`/`.yml` and `.json` are first-class codecs selected only by extension and both map to the same typed `Manifest`. YAML is read through `ctl_core::input`, after `App::discover` installs the repository's `.config/input.<ext>` limits with `use_repo_limits` and `main` prints each loosened limit to stderr; every change is a `ManifestEdit` in `src/manifest_edit.rs`, applied to the typed manifest and through yamled to the YAML text, which must read back as the typed result. JSON manifests and bootstrap `init` are written in full. An operation edits the manifest text snapshotted at its start (`forkctl/manifest.source`). Git-private state and the JSON API remain JSON.
- Askama templates own generated Markdown document structure.

## Product invariants

- Patch intent is explicit; forkctl never routes changes by filename inference.
- One clone has at most one active patch.
- A patch commit carries its three managed trailers, then the patch's declared `trailers` in manifest order. `check` compares only the keys a patch declares, so a trailer a hook or signing tool adds under another key never fails it. `PATCHES.md` gains its `Trailers` section only when a patch declares one, so ledgers without trailers keep their bytes.
- `check` is the sole validation command: full repository by default, staged index with `-s`.
- `patch refresh` captures staged by default and owns StGit targeting plus all generated bookkeeping.
- Checks never stage or mutate.
- Every source patch has one deterministic generated export; tooling patches have none.
- One typed current-operation journal exposes status/continue/abort.
- Operation-scoped commands read the Git-private manifest snapshot, so an unreadable tracked manifest never blocks status, continue, or abort.
- Historical dropped patches are bound to the exact annotated recovery tag object preserving the old stack.
- A rebase that leaves a surviving patch touching fewer paths records the lost paths as recovery-bound replay evidence; path disappearance is never silent and never attributed to upstream without proof.
- A patch may declare checks: commands that must exit zero, with `{files}` expanded from globs that default to the declaring patch's scope and may reach anywhere. Scope governs what a patch may modify, never what it may check.
- A check whose globs match no tracked file fails as stale rather than passing vacuously, so a moved or deleted subject can never silently disarm it.
- Checks observe the applied stack by default, or the declaring patch's own commit when declared `at: patch`; both stages run with a disposable clone as cwd and no origin remote. Declared commands are trusted user-level code, not a hostile-code sandbox.
- Forkctl ships no checking tooling and embeds no parser, query language, or scripting runtime; a check names whatever the consumer provides.
- Publish covers every unpublished downstream state: idempotent when identical, fast-forward when the published tip is an ancestor, and otherwise an annotated recovery tag at the overwritten published tip plus one atomic explicit-ref push under one exact lease, with no fallback.
- An identical branch never clears a ready operation until every required remote recovery ref matches; missing evidence is repaired atomically and mismatched evidence fails closed.
- Every rewrite publication requires exact evidence of the tip it overwrites: the reviewed rebase lease, or the fetched downstream tracking ref when no operation is in flight.
- Forkctl does not install hooks, edit `core.hooksPath`, or administer provider branch policy.
- No compatibility reader, alias, or fallback exists for older forkctl contracts. The one migration is `forkctl upgrade`, which rewrites a manifest schema 1 in place as schema 2; `src/manifest_upgrade.rs` and the schema 1 hint in `App::discover` are its only readers of the old keys, and all three are removed together.

## CLI and integration

- Supported runtimes are Linux and macOS. Windows remains unsupported while mounted tasks require a POSIX shell and declared checks execute through `sh -c`; PowerShell completion generation does not imply Windows runtime support.
- Pull requests and pushes to `main` must pass `verify`, `test:isolated`, and `build` on GitHub's free public-repository `ubuntu-26.04` hosted runner. The same gates run on `macos-latest` when `release.yml` publishes a release, or via `workflow_dispatch` — not on every PR. `release.yml` calls verctl's reusable release workflow on every push to `main`: it publishes each version commit not yet fully released to crates.io and creates its release, the asset matrix declared in `.config/ver.yaml` uploads `forkctl_<version>_macos_arm64.tar.gz` and a glibc and a musl tarball for Linux x64 and arm64 (`_linux_x64`, `_linux_arm64`, `_linux_x64_musl`, `_linux_arm64_musl`), with each musl tarball built natively on its own architecture runner using `actions/musl-tools`, signs them with the packslip manifest `.config/packslip.toml` into `packslip.sigstore.json` (mise installs, locks, and completes forkctl through its `packslip:` backend), and it opens the Version PR on `verctl/release/main`. When the pushed commit carries the new tag, `release-macos.yml` runs the macOS gates and `mounted-task.yml` runs `examples/mise.toml` at the tag and requires `mise run fork --version` to report that version. Bump the workflow pin with the verctl pin in `mise.release.toml`. Only the reusable workflow's publish, asset, and Version PR jobs write, because tagging, uploading, and the Version PR branch need it. Install cargo-deny, cargo-machete, and nextest as GitHub release tarballs, not `cargo:` source builds. Toolchain restore is the `mise-action` cache; builds go through mr-boxington (`mr_boxington = true` on the stable rust entry, `victor-software-house/mr-boxington-action`, our fork of `jdx/mr-boxington-action`, in CI). `deny:advisories` needs the network, so it runs in CI and not in `verify`. Pin every external action to a full commit SHA and keep workflow permissions read-only unless a new capability proves otherwise.
- Keep core verbs top-level. Use `patch`, `operation`, and `api` subcommands only for distinct actions; modes of one operation are parameters, not optional subcommands.
- Leaf parameters are orthogonal and composable, with repeatable values, visible defaults, and collision-audited short forms.
- The root parser carries `env_prefix = "FORKCTL"` (ctl-core's `EnvPrefix`), so every long option reads `FORKCTL_<LONG>`, `FORKCTL_MANIFEST` included. ctl-core's `App` runs `env_under_flags` before the parse, so the command line wins. Integration tests start the binary with every `FORKCTL_*` variable removed, through `support::clear_forkctl_env`.
- The root parser carries `env_prefix = "FORKCTL"` (ctl-core's `EnvPrefix`), so every long option reads `FORKCTL_<LONG>`; ctl-core's `App` runs `env_under_flags` before the parse, so the command line wins. Integration tests start the binary with every `FORKCTL_*` variable removed, through `support::clear_forkctl_env`.
- Help, Usage KDL, shell completion, CLI requests, and JSON Schema derive from the authoritative Clap/protocol types rather than copied literals.
- Pretty help, result tables, notices, and errors fit the detected terminal width; redirected output may use the standard `COLUMNS` fallback. JSON and generated machine contracts never reflow.
- The remote catalog exposes one mounted `fork` file task using `dir = "{{cwd}}"`, exact task tools, the directives `ctl_core::mount_directives("fork")` returns (`raw = true`, `raw_args = true`, and the `#USAGE mount` line), and `exec forkctl "$@"`. `raw` hands the caller exactly what forkctl wrote: without it, in `prefix` output mode, mise relays each line and wraps it in colour whenever its own colour is on, as under `CLICOLOR_FORCE=1` into a pipe. Operators run `mise run fork status` with no `--`. The `--` in the mount is mise's completion bootstrap only.
- VSH Lefthook defaults call `mise run fork check -s` on pre-commit and `mise run fork check -q` on pre-push; other managers call the same commands.
- `src/skill.rs` and `src/skill/topics.rs` declare the structured progressive Agent Skill served natively by `ctl-core` (`forkctl skill`, `forkctl skill <topic>`, `forkctl skill --stub`, and `forkctl describe --json`), deriving the command inventory from Clap's `CommandCatalog`. Release tarballs generate `share/skills/forkctl/SKILL.md` via `assets.generated` in `.config/ver.yaml` and expose it through `.config/packslip.toml`.
- Lifecycle fixtures use real Git/StGit binaries inside a private `tempfile` root with private HOME/XDG/Git configuration/templates, deterministic identity/time/locale, and command-local environment only; never inherit operator Git config or mutate the test process environment.
- `mise run test:isolated` runs the cargo-nextest suite one test at a time (`--test-threads=1`); keep ordinary lifecycle tests container-free unless the scenario actually requires another OS, daemon, network, or toolchain image.

## Versioning

`[workspace.package].version` is the only forkctl release-version source. verctl owns it: a code change ships a `.changeset/<slug>.md` fragment in its pull request, the Version PR bumps the version from those fragments, writes `CHANGELOG.md`, and rewrites the forkctl pins declared in `.config/ver.yaml`. Only the operator merges the Version PR, so no release happens on its own. Work that changes no code ships no fragment. Root `mise.toml` is the only source for the minimum mise, StGit, Usage, and GitHub CLI versions; `rust-toolchain.toml` and `mise.toml` pin the same stable Rust, which `rust-version` equals; `mise.toml` pins Lefthook for the hook test and `mise.dev.toml` for the hooks, and `version:check` keeps them equal. `mise run version:sync` regenerates the locks and every tool pin; `version:check`, run by `verify:features` inside `verify`, rejects drift. Continue patch releases; do not introduce a minor bump without explicit operator direction.

## Repository setup

CI sets explicit Cargo and rustup homes beneath mise's data directory, so mise provisions its own rustup and caches the actual toolchains instead of reusing runner-installed proxies.
Both stable and nightly use minimal profiles with explicit components.
The macOS gate verifies the provider and compiler paths; a manual dispatch skips the install cache to prove cold provisioning before running the normal gates.

The repository setup comes from the shared Copier template (project `rust-crate`, layout `workspace`): `.copier-answers.yml` records its tag and answers.
Take a new tag with `copier update --defaults` and check `git diff --check` before committing.
`ci.yml` and `template.yml` call the shared workflows of the public actions repository at the commit the template pins, reported as `verify / Verify` and `template / Template`.
The drift check fails only a pull request that changes `.copier-answers.yml` without reaching the newest tag, and a push to `main` or the daily run keeps a "Template update available" issue open while a newer tag would change a file.
A rule forkctl needs goes into an answer.
`ci.yml` is pure template-rendered and runs `verify:lint`, `verify:test`, `verify:doc`, `verify:features`, `test:isolated`, and `build` as parallel `verify_tasks` shards with R2 `mbx` caching.
The local edits to rendered files are the `qctl-close` pre-push command in `lefthook.yml` and the exclusions and ignores in `.rumdl.toml`.

`mise.toml` pins stable Rust for build, lint, and test, and a dated nightly for `rustfmt.toml`'s unstable options and for `doc`, which builds rustdoc as docs.rs does.
The shared template tasks live in `.config/mise/conf.d/` and `.config/mise/scripts/`.
`mise.toml` composes `verify` from the shards in `mise-tasks/verify.toml` (`verify:static`, `verify:lint`, `verify:test`, `verify:doc`, `verify:features`) plus `check:versions`.
forkctl's own tasks are `check:features` in `mise-tasks/check/features.sh`, the verify shards in `mise-tasks/verify.toml` (`verify:features` includes `version:check`), and the tasks in `mise-tasks/forkctl.toml` (`test:isolated`, `format:fix`, `lint:fix`, `version:sync`, `version:check`, `build`).
`check:repo` is the template's (TOML lint and format, Markdown, spelling, workflows, workflow policy, mise layout, OpenSpec); never edit `check:repo`.
`test` and `test:doc` sit inline in `mise.toml` so they override `.config/mise/conf.d/rust.toml`.
Local work loads the `dev` profile, whose `mise install` arms the git hooks; CI sets `MISE_ENV=ci`.

## Checks

```sh
mise run verify
mise run build
```

Every release must additionally be exercised through the immutable mise catalog and the published binary against disposable real Git/StGit remotes, including bootstrap, active patch capture, hooks, abort/continue, rebase history hydration, stale lease, protected-branch rejection, and successful atomic publication. `release.yml` publishes to crates.io with the `CARGO_REGISTRY_TOKEN` repository secret; no release step runs on a workstation.

## Changes

1. `tasks.yaml` is the work queue, with prefix `FRK`. Operate it with `mise run q status`, `mise run q check`, and the other qctl verbs; `mise run q instructions` is the installed contract. Never edit `tasks.yaml` by hand. A commit-body trailer `Closes FRK-NNN` archives the row on pre-push.
2. Plan a behaviour or contract change as an OpenSpec change in `openspec/changes/<name>/` before writing code. `openspec/config.yaml` holds this repository's context and rules, and `openspec validate <name>` checks the change.
3. One OpenSpec change maps to one row, and the row's `plan` names the change's `proposal.md`. Work that changes no behaviour or contract, such as CI or cleanup, has a row and no change.
4. Before calling work done, run `mise run q check` and `openspec validate --all --strict`.
