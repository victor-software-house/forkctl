# forkctl

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/banner-dark.svg">
  <img src="docs/banner.svg" alt="forkctl — Downstream forks as audited StGit patch stacks.">
</picture>

Explicit, audited lifecycle control for downstream forks carried as [StGit](https://stacked-git.github.io/) patch stacks.

Forkctl is a Rust policy CLI over real `git` and `stg` commands. The operator declares patch intent; forkctl owns staged capture, targeted refresh, generated exports/ledger/manifest, recovery evidence, exact-lease publication, and typed CLI/API output.

Clap and the local JSON API execute the same typed handlers. Domain modules never print, detect terminals, or construct tables. Forkctl maps its versioned protocol onto ctl-core semantic documents; ctl-core alone owns pretty/JSON/colorless rendering, help, streams, width, styling, and tables. Serde/Schemars retain the JSON contract and JSON Schema 2020-12.

## Consumer setup

```toml
min_version = "2026.12.18"

[settings]
experimental = true
lockfile = true

[env]
FORKCTL_MANIFEST = "patches/fork.yaml"

[task_config]
includes = [
  "git::https://github.com/victor-software-house/forkctl.git//tasks/fork?ref=<immutable-ref>",
  "mise-tasks",
]
```

The remote catalog exposes one mounted task with the full forkctl grammar:

```sh
mise run fork --help
mise run fork status
mise run fork check
mise run fork patch refresh
```

The task uses `dir = "{{cwd}}"`, exact task-local tools, `exec forkctl "$@"`, and a Usage spec generated directly from Clap. The task is `raw`, so piped output such as `mise run fork --format json status | jq` is exactly what forkctl wrote, with no line prefix or colour that mise would otherwise add in `prefix` output mode. `task_config.includes` replaces mise's default task directories, so retain `mise-tasks` only when the repository has local file tasks.

## Patch workflow

```sh
mise run fork patch create downstream-change \
  -l source \
  -p 'Describe why this downstream change exists.' \
  -u not-submitted \
  -d 'Upstream provides the required behavior.' \
  -s 'src/**' -s 'tests/**'

# edit normally
git add src/example.rs tests/example.rs
mise run fork check -s
mise run fork patch refresh
mise run fork patch finish
```

`patch create` records metadata-only active intent. `patch refresh` captures the index by default, targets the correct StGit patch, runs the consumer pre-commit hook, regenerates deterministic evidence, refreshes bookkeeping, and leaves the patch active for more edits. `patch finish` requires no remaining changes, runs the full check, and clears active state.

### Remove or temporarily disable a patch

```sh
mise run fork patch remove old-policy --reason 'Upstream now provides it'
mise run fork publish

mise run fork patch disable optional-feature --reason 'Not needed on this host'
mise run fork publish
mise run fork patch enable optional-feature
mise run fork publish
```

All three transitions require a clean fully checked stack and no active patch.
They create an annotated recovery tag and publication operation, mutate the
series through StGit, regenerate the manifest/ledger/exports, and stop at the
same exact-lease atomic `publish` gate as rebase. The bookkeeping patch cannot
be removed or disabled.

Disabled patches are absent from the source tree and active StGit series. Their
metadata, former commit, original position, reason, and recovery evidence remain
under `disabled_patches`; fresh clone hydration fetches those recovery tags.
Enabling imports the preserved patch at its former position with a 3-way apply
and can continue or abort through the normal operation journal on conflict.
Permanent removal writes the same evidence to manifest history instead.

Explicit alternatives:

```sh
mise run fork patch refresh --all
mise run fork patch refresh -p src/example.rs -p tests/example.rs
mise run fork patch refresh -n             # semantic dry-run plan
```

A patch that carries another author's code credits them with a commit trailer:

```sh
mise run fork patch edit downstream-change \
  --trailer 'Co-authored-by=Ada Lovelace <ada@example.com>'
```

`--trailer KEY=VALUE` is repeatable on `patch create` and `patch edit`, and the trailers follow `Drop-When` in the commit message in the order given. On `patch edit` it replaces the whole list, and `--clear-trailers` removes it. A key may repeat with different values, so a patch can credit several co-authors. The key is ASCII letters, digits, and hyphens starting with a letter, and may not be `Downstream-Reason`, `Upstream-Status`, or `Drop-When` in any case; the value is one non-empty line.

Persistent ownership uses `scope` globs (`*` stays within a segment; `**` crosses directories). One-shot capture uses Git pathspecs. Forkctl never guesses intent.

Declarative contracts may be added after their files exist:

```sh
mise run fork contract edit -a 'vendor/**' -r 'FORK.md=forkctl check'
mise run fork contract edit --clear -r 'FORK.md=forkctl check'
```

Without `--clear`, entries append uniquely. `--clear` explicitly replaces the complete contract set after validating all supplied required text.

## Declared checks

Structural validation answers the question a clean merge cannot: does this patch still do what it says — and does it still cover everything it needs to?

A patch encodes the cases that existed when it was written. The drift that breaks a long-lived fork is upstream introducing cases it never covered: a new call site, a new trait implementor, a new enum variant, in files the patch does not own and that may not have existed. So a patch declares **checks**: ordinary commands that must succeed, scoped by glob.

```sh
mise run fork patch create terminal-guard \
  -l source \
  -p 'Route every terminal spawn through the downstream guard.' \
  -u not-submitted \
  -d 'Upstream guards terminal spawning.' \
  -s 'crates/terminal/**' -s 'fork-rules/**' \
  -C 'unguarded-spawn=ast-grep scan --rule fork-rules/unguarded-spawn.yml {files}' \
  -g 'unguarded-spawn=crates/**/*.rs'
```

| Option | Meaning |
|:--|:--|
| `-C NAME=COMMAND` | declare a check; `{files}` expands to the checked files, shell-quoted |
| `-g NAME=GLOB` | restrict a declared check; repeatable, **defaults to the declaring patch's scope** |
| `--check-at NAME=stack\|patch` | choose the tree the check observes; defaults to `stack` |
| `--clear-checks` | replace the complete check set |

**Exit status is the verdict.** Zero passes; anything else is one typed `check_failed` finding naming the patch, the check, the exit code, and the first diagnostic line. No polarity flags and no expression language — a check is a command, so any tool works: `ast-grep`, `rg`, `grep`, `cargo`, a repo script.

Globs default to the declaring patch's scope and **may reach anywhere in the repository**. Scope governs what a patch may *modify*; a check only reads, and the invariants a fork depends on are usually about upstream code it does not own.

### Covering cases the patch never saw

Write a rule matching only the *unhandled* shape and let the tool's own exit status report it — the [Coccinelle](https://coccinelle.gitlabpages.inria.fr/website/) bad-pattern idiom. With `severity: error`, ast-grep exits non-zero exactly when the bad shape exists:

```yaml
id: unguarded-spawn
language: rust
severity: error
message: spawn_terminal bypasses the downstream guard
rule:
  all:
    - pattern: spawn_terminal($$$ARGS)
    - not:
        inside:
          kind: function_item
          has: { field: name, regex: ^spawn_terminal_guarded$ }
          stopBy: end
```

A caller added upstream in a crate the patch does not own now fails the check. The same shape expresses "every implementor of this trait must carry the downstream method" (`kind: impl_item` + `has` trait + `not: has` method).

For Rust exhaustiveness the sharpest check forbids a catch-all arm in the patched `match`: a new upstream enum variant then becomes a compile error, delegated to the tool that does it best.

### Stack or patch layer

`--check-at stack` (the default) checks out the complete applied series in a disposable clone. `--check-at patch` checks out the declaring patch's own commit instead, so an invariant can be verified for that layer alone — independent of what later patches do. Forkctl invokes commands with the clone as cwd and removes its origin, protecting the operator worktree from ordinary relative writes and accidental pushes.

Declared commands remain trusted repository code running with the operator's user privileges; the clone is an execution boundary, not a security sandbox. Review declarations before running them.

### Stale globs

A check whose globs match **no tracked file fails as stale**. A command over an empty file list usually succeeds, so a moved or deleted subject would otherwise disarm the very check that was watching it:

```text
check_glob_stale · guarded-spawn: unguarded-spawn
crates/**/*.rs matches no tracked file, so the check would pass over nothing;
its subject moved or was removed
```

### Execution

`check` runs declared checks after structural validation, in manifest order, so they gate `patch refresh`, `patch finish`, `rebase`, and both hook checks. Commands run through forkctl's process layer with repository-local Git variables cleared and an explicit cwd, `sh -c`, and shell-quoted `{files}`. Checks and their commands are rendered in the generated ledger, so what a fork enforces is audited alongside why each patch exists.

Forkctl ships no checking tooling and embeds no parser, query language, or scripting runtime. A check names whatever the consumer's own `mise.toml` provides.

> ▲ A declared check is a command from a tracked manifest, executed by `check` — including in hooks and during fresh-clone `init` hydration. This is the same trust shape as repository-declared Lefthook hooks or mise tasks. Review a fork's manifest before hydrating a clone you do not control.

Checks describe what tools can see. Whether patched code is still reached belongs to the consumer's build and tests.

## Check, rebase, and publish

```sh
mise run fork status
mise run fork check                         # full clean-repository audit
mise run fork check -s                      # staged index against active patch
mise run fork rebase -o refs/heads/main
mise run fork operation status
mise run fork operation continue
mise run fork publish
```

Rebase creates an immutable annotated recovery tag, captures the remote lease and old ordered stack, delegates to `stg rebase --merged`, generates a Git-private range-diff report, and records dropped patches in operation-level recovery-bound history. It never publishes.

A patch whose complete effect disappears into the new base is dropped into history. A surviving patch that touches fewer paths records those lost paths as `path_changes` history bound to the same recovery tag and rendered in the ledger. This audits the replay delta without claiming whether upstream, conflict resolution, or another replay effect caused it.

`operation status`, `continue`, and `abort` expose the typed in-flight journal. `operation abort -n` reports the restoration plan; `operation abort -y` restores and checks old state before clearing the journal. While an operation is in flight, `status`, `operation status`, `operation continue`, and `operation abort` read the Git-private manifest snapshot, so an unreadable tracked manifest cannot block recovery.

Publish covers every unpublished downstream state, not only rebases:

| Local state versus published branch | Publish behavior |
|:--|:--|
| identical | reports `already_published` and pushes nothing |
| published tip is an ancestor | fast-forward push under an exact lease; no recovery tag required |
| rewritten history | creates an immutable annotated recovery tag at the **overwritten published tip**, then pushes tag plus branch atomically under an exact lease |
| rewritten history after a reviewed rebase | reuses the rebase recovery tag when it already preserves the overwritten tip, otherwise publishes both |

If the branch already matches while a ready operation remains, `publish` verifies every recorded recovery ref before clearing the local journal and snapshot. Exact refs make the retry idempotent; missing required evidence is published atomically under the unchanged branch lease, while mismatched evidence fails closed.

Every rewrite requires exact evidence that it was computed against the current published tip: the reviewed rebase lease when an operation journal exists, otherwise the fetched downstream tracking ref. A remote that advanced beyond that evidence fails with `remote_advanced` and changes no ref. There is no force, lease, or atomic fallback and no provider ruleset administration.

Pretty `publish` streams `git push` and hook output to stderr as it happens (pre-push Jest, husky, remote progress). `--format json` and `api call` still capture that output and keep stderr empty.

### Scheduled proposals in GitHub Actions

A scheduled `publish --propose` job needs a GitHub App installation token, not the workflow's `GITHUB_TOKEN`. A rebase replays upstream changes to `.github/workflows/`, and `GITHUB_TOKEN` can never be granted `workflows: write`. A pull request opened with `GITHUB_TOKEN` also starts no workflows, so the proposal would get no CI.

victor-software-house runs one private App for this, `forkctl`, shared by every fork that runs scheduled proposals:

| Permission | Access | Used for |
|:--|:--|:--|
| Contents | write | pushing `forkctl/proposal/<branch>`, including workflow files from upstream |
| Workflows | write | the same push when it changes `.github/workflows/` |
| Pull requests | write | creating and updating the proposal pull request via GitHub REST |
| Metadata | read | required by GitHub |

It subscribes to no events and has no webhook. It is installed on selected repositories only, and a fork is added when it moves to `publish: propose` with a scheduled workflow. The org variable `FORKCTL_APP_CLIENT_ID` and the org secret `FORKCTL_APP_PRIVATE_KEY` are scoped to the same repositories. The calling workflow mints a token per run with `actions/create-github-app-token` (`client-id`, `private-key`), checks out with it, and passes it to `publish --propose` as `GITHUB_TOKEN` or `GH_TOKEN`. Promotion stays a manual `publish --promote`.

### Native GitHub authentication and bootstrap

Bootstrap `init` on a GitHub remote creates a missing downstream branch directly via the GitHub REST API (or Smart HTTP `git-receive-pack` with an absent lease when the base commit is not yet on the remote) and sets the repository's default branch unless `--no-set-default-branch` (`FORKCTL_NO_SET_DEFAULT_BRANCH`) is passed.
`publish --propose` and `publish --promote <pr-url>` push proposal branches over Smart HTTP with an exact lease and manage pull requests directly via GitHub REST without invoking `gh` or local `git push` hooks.
Credentials resolve in order: `GITHUB_TOKEN`, then `GH_TOKEN`, then `--github-token-cmd` (`FORKCTL_GITHUB_TOKEN_CMD`, cached for 5 minutes by default and overridable with `FORKCTL_GITHUB_TOKEN_CMD_TTL`).
Enterprise hosts opt in via `--github-host` (`FORKCTL_GITHUB_HOST`).
When no token is available, forkctl fails closed with a pre-filled GitHub token creation URL.

## Hooks

Forkctl exposes ordinary read-only checks and does not own a hook manager:

```yaml
pre-commit:
  commands:
    forkctl-staged:
      run: mise run fork check -s
pre-push:
  commands:
    forkctl-check:
      run: mise run fork check -q
```

Checks never stage or rewrite. Forkctl's production process layer clears Git repository-local hook variables before nested/foreign repository commands while preserving transport and authentication variables.

## CLI, help, and completion

```sh
forkctl patch refresh --help
forkctl completion zsh
forkctl completion nu
forkctl completion pwsh
forkctl --usage-spec=fork
```

Most long options have collision-audited mnemonic shorts. Leaf parameters are grouped by subject, metadata/scope, capture, execution, and output. Help is generated from Clap metadata through ctl-core; no second parameter specification exists. Pretty help, result tables, notices, and errors wrap to the detected terminal width; captured non-TTY output may provide the standard `COLUMNS` fallback. JSON, schemas, Usage KDL, and completion scripts never reflow.

Every long option also reads `FORKCTL_<LONG>`, such as `FORKCTL_FORMAT=json` or `FORKCTL_MANIFEST=patches/fork.yaml`. A flag on the command line wins over its variable, and an empty variable counts as unset. Help shows each variable beside its flag.

Completion supports bash, elvish, fish, nu (also spelled `nushell`), powershell (also spelled `pwsh`), and zsh, the names mise and packslip use, including commands, flags, enum values, files, local Git remotes/refs, live patch names, and current operation values. Candidate lookup is local and fail-silent.

## Local JSON API

```sh
forkctl status --format json
forkctl api schema --document bundle
printf '%s' '{"protocol_version":2,"manifest":"patches/fork.yaml","mode":"execute","request":{"command":"check","arguments":{"scope":"repository"}}}' \
  | forkctl api call
```

The API already accepts complete typed command arguments from JSON on stdin; `manifest` selects either a YAML or JSON manifest path. This is the generic programmatic interface — no second stdin argument grammar exists.

Requests use dotted command names such as `patch.refresh` and `operation.abort`, command-specific typed arguments, and `mode: execute|plan`. Success, plan, notice, error, and error-detail types are schema-derived. JSON stdout is exactly one response and stderr is empty. JSON is never coloured, whatever `CLICOLOR_FORCE` or `FORCE_COLOR` say, and a parse error under `--format json` is a JSON error even when the bad argument comes first.

Schema documents: `bundle`, `manifest`, `invocation`, `response`, `active-state`, `operation`.

## Manifest

YAML is the default human-authored format:

```yaml
%YAML 1.2
---
schema: 2
downstream:
  remote: origin
  branch: main
  recovery_tag_prefix: forkctl/recovery
upstream:
  remote: upstream
  url: https://github.com/example/project.git
  fetch_ref: refs/heads/main
base:
  target:
    type: branch
    selector: refs/heads/main
    commit: '0000000000000000000000000000000000000000'
  canonical: '0000000000000000000000000000000000000000'
  stack: '0000000000000000000000000000000000000000'
documents:
  ledger: PATCHES.md
  exports: patches/downstream
bookkeeping_patch: fork-tooling
patches:
  - name: downstream-change
    layer: source
    purpose: Describe why this downstream change exists.
    upstream_status: not-submitted
    drop_when: Upstream provides the required behavior.
    trailers:
      - key: Co-authored-by
        value: Ada Lovelace <ada@example.com>
    scope:
      - src/**
      - tests/**
    checks:
      - name: downstream-hook
        run: grep -q downstream_hook {files}
        glob: []
        at: stack
      - name: unguarded-call
        run: ast-grep scan --rule fork-rules/unguarded-call.yml {files}
        glob:
          - crates/**/*.rs
        at: stack
disabled_patches: []
history: []
contracts:
  allow_base: []
  required_text: []
```

The extension selects the codec: `.yaml`/`.yml` reads and rewrites canonical YAML; `.json` reads and rewrites canonical JSON. Both deserialize into the same typed `Manifest`, execute the same handlers, and produce the same generated evidence. Unknown or missing extensions are rejected — forkctl never sniffs bytes or silently changes a file's format.

YAML is read through ctl-core's input reader, which refuses duplicate keys, merge keys, and booleans other than `true` and `false`, and applies serde-saphyr's default size and nesting limits, which a repository may change under `limits:` in `.config/input.<ext>` (default `.config/input.toml`); forkctl prints a warning on stderr on every run for each limit raised above the default. Anchors and aliases are allowed. A command that changes a YAML manifest edits only the nodes it changes, so comments, key order, and formatting elsewhere survive; an edit that would go through an anchor or alias, or into a flow collection yamled cannot edit in place, fails with `manifest_invalid` and leaves the file unchanged. `init` writes a new manifest in full. JSON remains available for generated consumers; YAML is the readable default. Git-private operation/active state, API stdin/stdout, pretty/JSON output selection, and JSON Schema remain JSON.

A patch's `layer` is `source` or `tooling`, and a base target's `type` is `commit`, `branch`, or `tag`. Manifest schema 1, which forkctl 0.0.48 and earlier wrote, named both of these, and a history entry's `event`, `kind`. `mise run fork upgrade` rewrites such a manifest in place as schema 2, regenerates the ledger, and refreshes the bookkeeping patch; run it on a clean worktree with no operation in progress.

Every patch commit carries matching `Downstream-Reason`, `Upstream-Status`, and `Drop-When` trailers, followed by the patch's `trailers` in manifest order. For each key a patch declares, `check` requires the commit's values for that key to equal the manifest's, in order; a trailer whose key the manifest never names, such as `Signed-off-by` from a hook, is not compared. `PATCHES.md` lists the declared trailers in a `Trailers` section, present only when a patch declares one. Source patches precede tooling patches. Every source export is generated deterministically as `<exports>/<order>-<name>.patch`; tooling patches have no export. The final tooling patch owns manifest, ledger, exports, and integration files.

## Bootstrap and clone hydration

Without a manifest, `init` requires explicit repository/base/document/bookkeeping arguments and `HEAD` exactly at the resolved base. Repeatable `--allow-base GLOB` and `--required-text PATH=TEXT` options initialize declarative contracts without manual manifest edits. It creates the initial bookkeeping patch and never imports legacy commits. Untracked files inside the bookkeeping scope, such as the `mise.toml` that mounts the fork task, join that patch; any other change refuses. A missing downstream branch is created at the base under an absent lease, and the branch is set to track the downstream remote, so the first `patch refresh` and `publish` need no manual step.

With a manifest, `init` idempotently reconstructs StGit metadata, skips history recovery tags already present locally at the recorded object, fetches only the exact missing recovery refs named by history, and reports an actionable error naming any recovery tag the downstream remote no longer serves before running the full check.

## Agent skill

Each release tarball ships the Tier 1 Agent Skill stub at `share/skills/forkctl/SKILL.md` (generated by `forkctl skill --stub` and indexed by `.config/packslip.toml`). The stub directs coding agents to `forkctl skill`, `forkctl skill <topic>`, and `forkctl describe --json` for the live installed contract: explicit patch intent, staged capture, checks, operation recovery, rebase review, exact-lease publication, and typed automation.

Clap remains the command grammar. `src/skill.rs` and `src/skill/topics.rs` declare the progressive skill overview and topic documents natively via `ctl-core`.

## Direct installation

Each release carries five tarballs and a signed packslip:

| Platform | Tarball |
|:--|:--|
| macOS arm64 | `forkctl_<version>_macos_arm64.tar.gz` |
| Linux x64, glibc | `forkctl_<version>_linux_x64.tar.gz` |
| Linux arm64, glibc | `forkctl_<version>_linux_arm64.tar.gz` |
| Linux x64, musl | `forkctl_<version>_linux_x64_musl.tar.gz` |
| Linux arm64, musl | `forkctl_<version>_linux_arm64_musl.tar.gz` |

`packslip.sigstore.json` signs the tarballs and the packslip manifest `.config/packslip.toml`, which names the executable, the shell completions, and the archive-shipped skill.
mise's packslip backend installs, locks, and completes forkctl from it, and links its skill:

```sh
mise use packslip:victor-software-house/forkctl
```

mise picks the glibc build on a glibc host and falls back to the musl build when the host's glibc is older or absent.
Cargo installs from crates.io too:

```sh
cargo install forkctl --locked
```

Forkctl supports Linux and macOS. Windows is not currently supported: the mounted mise tasks use a POSIX shell, and declared checks execute through `sh -c`. Shell completion generation for PowerShell remains available for compatible Unix-hosted PowerShell environments.

Successful interactive commands check crates.io at most once every 24 hours and print one concise notice when a newer version is available. Checks time out after one second, fail silently, never run for JSON/completion/non-TTY output, and can be disabled with `FORKCTL_NO_UPDATE_CHECK=1`. Forkctl never overwrites its own executable: Cargo or the repository's pinned mise catalog remains the update owner.

Provide supported `git` and `stg` executables on `PATH`, plus whatever tools your declared checks invoke; the mounted mise task provisions exact Git/StGit versions automatically.

## Future architecture

The reviewed [composed-upstreams goal](goals/forkctl-composed-upstreams/goal.md) proposes composition-owned repositories assembled from exact file/directory projections of multiple Git sources, followed by one ordered patch stack. Its [facts](goals/forkctl-composed-upstreams/facts.md), [design](goals/forkctl-composed-upstreams/design.md), [requirements](goals/forkctl-composed-upstreams/requirements.md), [research](goals/forkctl-composed-upstreams/research.md), [decisions](goals/forkctl-composed-upstreams/decisions.md), and [implementation plan](goals/forkctl-composed-upstreams/plan.md) also define rewrite/append history and reviewable GitHub Actions proposals.

That package is future architecture only; the current release continues to implement the single-upstream lifecycle documented above.

## Development

```sh
mise install --locked
mise run verify
mise run test:isolated
mise run build
```

`mise install` also arms the git hooks: local work loads the `dev` profile from `.miserc.toml`, whose `mise.dev.toml` runs `lefthook install` after every install. CI sets `MISE_ENV=ci` and never loads it.

Pull requests and pushes to `main` run those gates on GitHub's free public-repository `ubuntu-26.04` hosted runner. The same gates run on `macos-latest` when `release.yml` publishes a release, or via `workflow_dispatch`. `release.yml` runs verctl's reusable release workflow, which builds the macOS arm64 asset and the glibc and musl Linux x64 and arm64 assets, signs the packslip, then runs the documented mounted `fork` task against the released binary. cargo-deny, cargo-machete, and nextest come from GitHub release tarballs; `mise-action` restores the toolchain, and `victor-software-house/mr-boxington-action`, our fork of `jdx/mr-boxington-action`, restores the mr-boxington build cache. External actions are pinned to immutable commits; CI has read-only repository permissions.

`mise run test` runs the suite with cargo-nextest, which gives every test its own process and runs them in parallel. `test:isolated` runs the same suite one test at a time (`--test-threads=1`). Real Git/StGit lifecycle tests use a fresh `tempfile` sandbox with private HOME/XDG/Git configuration/templates, deterministic identity/time/locale, and command-local environment; they never read operator aliases, credential helpers, hooks, or global config. Mounted-task tests reuse only the caller's mise installation store for the repository's exact pinned tools, and the mounted task explicitly requests Rust's minimal profile. Containers are reserved for future scenarios that actually require another OS, daemon, network, or toolchain image.

CI sets Cargo and rustup homes inside mise's data directory, so mise provisions and caches the full toolchain instead of reusing the runner's Rust installation.
Profiles and components are explicit, and compiler proxies cannot auto-install missing toolchains.
A manual macOS gate skips the install cache and verifies the provider, compiler sysroot, Clippy and nightly rustfmt before running the full suite.

`[workspace.package].version` is the sole forkctl release source, bumped by the verctl Version PR from `.changeset/` fragments; merging that PR lets `release.yml` publish it. Root `mise.toml` is the sole source for the minimum mise, StGit, Usage, and GitHub CLI versions, `rust-toolchain.toml` for the stable Rust it pins with `mise.toml`, and Lefthook in both `mise.toml`, for the hook test, and `mise.dev.toml`, for the hooks, which `version:check` keeps equal. After changing one, run `mise run version:sync`; it regenerates the locks and every tool pin. The verification gate rejects drift and runs rustfmt, denied-warning workspace Clippy, API/schema/help/completion tests, and disposable real Git/StGit lifecycle tests.
