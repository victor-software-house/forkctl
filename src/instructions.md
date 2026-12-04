# forkctl agent instructions

`forkctl` maintains one explicit audited StGit downstream patch stack.

## Invocation

```sh
mise run fork status
mise run fork operation status
```

Never `mise run fork --`.

The `--` in `#USAGE mount` is mise's completion bootstrap.

## Commands

| Command | Aliases | Purpose |
|:--|:--|:--|
| `init` | — | Bootstrap a new contract or hydrate a fresh clone |
| `status` | — | Inspect repository, patch, worktree, check, and operation state |
| `check` | — | Check the complete repository or the staged index |
| `patch` | — | Create, inspect, select, edit, refresh, or finish patches |
| `rebase` | — | Replay the declared stack onto an exact upstream target |
| `contract` | — | Edit declarative repository contracts |
| `upgrade` | — | Rewrite a manifest from forkctl 0.0.48 or earlier as this release's schema, and refresh the bookkeeping patch |
| `publish` | — | Publish the managed branch using the repository default, or an explicit mode |
| `operation` | — | Inspect, continue, or abort the current operation |
| `instructions` | — | Print the generated operator and repository contract |
| `completion` | — | Generate shell completion registration |
| `api` | — | Use the versioned local JSON API |

Always use the consumer's mise-provisioned task. Never call a PATH-global
`forkctl` or `stg` binary.

If a mid-stack refresh popped later patches that own `mise.toml`, the
mounted task disappears. Do not hunt install paths. Use the same mise
backend the task pins:

```
mise x packslip:victor-software-house/forkctl -- forkctl operation status
mise x packslip:victor-software-house/forkctl -- forkctl operation abort --yes
```

forkctl snapshots `mise.toml` and `mise.lock` into
`.git/forkctl/workspace/` at operation start. If they vanish from the
worktree, it restores them as temporary files so `mise run fork` still
works. Continue/abort remove those temps before StGit reapplies later
patches, so they cannot block `stg push`. The tracked manifest is not
copied into the worktree; the Git-private JSON snapshot already covers
operation continue/abort.

Everyday follow-up is a **new top patch**. `patch refresh` on a non-top
patch is refused unless you pass `--rewrite-below`. That flag unapplies
everything above the patch (including tooling that owns mise). It is
recoverable via `operation continue` / `abort`; it is not the everyday
edit path.

## Sources of truth

- Git commits and refs are canonical repository history.
- The manifest selected by `--manifest` or `FORKCTL_MANIFEST` is canonical policy, target provenance, patch metadata, and recovery-bound history.
- `.config/input.<ext>` (default `.config/input.toml`, also `.yaml`, `.yml`, `.jsonc`, `.json`) may set `limits:` to change the YAML reader's size and nesting limits for this repository. Each limit it raises above the default prints `forkctl: warning: …` to stderr on every run; a malformed file blocks the manifest with `manifest_invalid` until fixed.
- `PATCHES.md` and source exports are generated evidence; edit metadata with forkctl, not generated files.
- Active patch and current operation are typed Git-private clone state.

## Upgrading from forkctl 0.0.48

Manifest schema 2 names a patch's `layer`, a base target's `type`, and a history entry's `event`, where schema 1 named each `kind`.
When `status` reports a schema 1 manifest, finish or abort any operation with the release that started it, commit or discard worktree changes, then run `mise run fork upgrade`.
It rewrites the manifest in place, keeping every other byte of a YAML file, regenerates the ledger, refreshes the bookkeeping patch, and runs the full check.
`upgrade -n` shows the plan. On a schema 2 manifest it changes nothing.

## Patch workflow

1. `mise run fork patch create NAME -l source|tooling -p PURPOSE -u STATUS -d DROP_CONDITION -s SCOPE...` records explicit active intent.
2. Edit normally and stage with Git.
3. `mise run fork check -s` validates the index against the active patch without mutation.
4. `mise run fork patch refresh` captures staged files by default, refreshes the targeted StGit patch, regenerates evidence, and refreshes bookkeeping.
5. Repeat edit/stage/check/refresh as needed.
6. `mise run fork patch finish` runs the full check and clears active state.

`patch refresh -a` explicitly stages all changed paths owned by the patch. Repeated `-p PATHSPEC` limits capture to explicit Git pathspecs. Use `-n` / `--preview` on mutations to inspect the effect plan.

## Declared checks

A patch may declare commands that must succeed for it to still hold, so a rebase or refactor that quietly neutralizes it fails instead of passing:

- `-C NAME=COMMAND` declares a check; `{files}` expands to the checked files, shell-quoted. Exit 0 passes.
- `-g NAME=GLOB` restricts it; repeatable, and defaults to the declaring patch's scope.
- `--check-at NAME=stack|patch` selects the applied stack (default) or the patch's own commit in a disposable clone.
- `--clear-checks` replaces the complete set.

Globs are deliberately not limited to the patch's scope. Use a repository-wide check to catch cases the patch never covered — a new upstream call site bypassing a downstream wrapper, or a new trait implementor missing a downstream method. Write the rule to match the unhandled shape and let the tool exit non-zero. In Rust, forbidding a catch-all arm in a patched `match` delegates exhaustiveness to the compiler.

A check whose globs match no tracked file fails as stale, so a moved or deleted subject cannot silently disarm it.

Checks run during `check` after structural validation, so they gate `patch refresh`, `patch finish`, `rebase`, and both hook checks. They execute `sh -c` with repository-local Git variables cleared; provide their tools through the consumer's own mise configuration.

## Commit trailers

A patch may declare extra commit trailers, such as `Co-authored-by` for the author of upstream code it carries:

- `--trailer KEY=VALUE` on `patch create` or `patch edit` adds a trailer; repeatable, written after `Drop-When` in the order given. A key may repeat with different values.
- On `patch edit`, `--trailer` replaces the complete list and `--clear-trailers` removes it.
- A key is ASCII letters, digits, and hyphens starting with a letter, and is never `Downstream-Reason`, `Upstream-Status`, or `Drop-When` in any case. A value is one non-empty line.

`check` requires the commit's values for each declared key to equal the manifest's, in order, so a missing or extra value fails. A trailer whose key the patch never declares, such as `Signed-off-by` from a hook, is not compared.

## Stack lifecycle

- `mise run fork init` hydrates a fresh clone with StGit metadata and exact historical recovery refs. Without a manifest it requires explicit bootstrap arguments and a branch exactly at its selected base. The base may be a release tag outside the upstream branch: bootstrap records where it meets that branch as the canonical base, and the tag's own commits must match `--allow-base` before anything is pushed or written. Bootstrap adds untracked files inside the bookkeeping scope, such as the `mise.toml` that mounts this task, to the bookkeeping patch and refuses every other change. It creates a missing downstream branch at the base under an absent lease and sets the branch to track the downstream remote. Install hooks that call forkctl after bootstrap.
- `mise run fork status` is read-only and remains usable during conflicts.
- `mise run fork check` is the complete clean-repository audit.
- `mise run fork rebase -o REF` records exact recovery/lease evidence and delegates replay to StGit; it never publishes.
- A rebase that leaves a surviving patch touching fewer paths records the lost paths as recovery-bound history and reports them as `path_changed_patches`; inspect them before publishing. This is path-delta evidence, not a claim of upstream causality.
- Resolve conflicts with supported Git/StGit commands, then run `mise run fork operation continue`.
- `mise run fork operation status` reports the exact phase and next actions; `operation abort -n` plans restoration and `operation abort -y` performs it. Abort ends the operation once the restored stack matches the journal; if the restored stack then fails `check`, abort says so and the operation is still gone. These remain usable when an in-flight conflict leaves the tracked manifest unreadable.
- Review the range-diff report and consumer semantic checks before `mise run fork publish`.
- `mise run fork publish` uses the repository default (`downstream.publish`, shown by `status`). `rewrite` is the default: exact-lease rewrite with a recovery tag at the overwritten tip. `append` keeps that tip as an ancestor and fast-forwards. `propose` pushes `forkctl/proposal/<branch>` (net tree vs the current tip) under a lease on the tip it read, so a repeat updates the branch in place, and opens or updates its draft PR with `gh --repo` taken from the downstream remote URL. A missing or failing `gh` fails the command: before the push when forkctl looks up the PR, and after the push, retryable, when it creates or edits the PR. `publish --promote` moves the lease after the proposal tree matches HEAD.
- Set the default once: `init --publish append` or `contract edit --publish-mode append`. Override one shot with `--rewrite`, `--append`, or `--propose`. `--set-default MODE` persists a default without publishing.
- Parallel work is a worktree plus `init --downstream-branch wip/foo`. Two worktrees must not share one lease on the same branch.
- Publish is one atomic explicit-ref push with an exact lease and no fallback. A rewrite requires the published tip to equal the reviewed rebase lease, or the fetched downstream tracking ref when no operation is in flight; otherwise it fails with `remote_advanced`. Pretty mode streams `git push` and hook output to stderr; JSON captures it.

## Hook integration

Forkctl exposes commands; it does not own a hook manager:

- pre-commit: `mise run fork check -s`
- pre-push: `mise run fork check -q`

Checks never stage or rewrite. StGit refresh invokes the consumer's pre-commit hook and consumes its final index. A hook that leaves files dirty, such as a regenerated lockfile, fails the final check after the commit is written. A refresh or edit then stays an operation in phase `checking`: stage the paths the patch owns, such as a `mise.lock` the new pin rewrote, restore or remove the others, and run `mise run fork operation continue`; or run `operation abort -y`, which discards them. A remove, disable, enable, or rebase stays in `ready_to_publish`: restore those paths and run `mise run fork publish`, which checks again, or abort. `patch finish` refuses while any operation is in flight.

## Protocol

- ctl-core owns help, pretty/JSON/colorless rendering, streams, terminal width, styling, and tables; the versioned forkctl response remains the one data model.
- `--format NAME` selects the output and `--json` is `--format json`. With neither, a terminal gets `pretty` and a pipe gets `tsv`, so pass `--format pretty` or set `FORKCTL_FORMAT=pretty` to read the table in a pipe. `--no-color` forces colorless human output, and `--quiet` suppresses successful output in `pretty` and in the piped default; it conflicts with `--format json`.
- Every long option reads `FORKCTL_<LONG>`, such as `FORKCTL_FORMAT=json` or `FORKCTL_MANIFEST`. A flag on the command line wins over its variable, and an empty variable counts as unset.
- Every command takes its arguments from a document: `--input FILE`, or `--input -` for stdin with `--input-format NAME`, also read from `FORKCTL_INPUT` and `FORKCTL_INPUT_FORMAT`. A `.yaml`, `.yml` or `.json` file is read by its extension. Keys are long option names and positional ids, a repeatable option takes a list, and each value passes the argument's own parser. The command line wins over the environment, the environment over the document, and the document over the default; a key that loses is dropped. This `patch.yaml` holds the arguments of `mise run fork patch create --input patch.yaml`:

```yaml
name: tls-fix
layer: source
purpose: Keep the downstream TLS fix.
upstream-status: not-submitted
drop-when: Upstream takes the change.
scope:
  - src/tls/**
  - tests/tls/**
```

- `api call` reads one typed invocation and emits one JSON response.
- Every response, success or error, is the one JSON document on stdout under `--format json` and in `api call`.
- `api schema -d bundle|manifest|invocation|response|active-state|operation` emits JSON Schema 2020-12.
- `--usage-spec=fork` emits the mounted mise grammar from the Clap tree.
- `completion SHELL` supports bash, elvish, fish, nu (also `nushell`), powershell (also `pwsh`), and zsh.
- JSON stdout never contains subprocess or human output, and JSON is never coloured, whatever `CLICOLOR_FORCE` or `FORCE_COLOR` say. A parse error under `--format json` is a JSON error on stderr, even when the bad argument comes first.

## Safety

- Forkctl never guesses patch intent, stashes changes, edits hook configuration, or administers remote branch policy.
- Upstream push URL must remain `DISABLED`.
- Dirty worktrees, incomplete active patches, unresolved operations, scope drift, evidence drift, stale leases, and non-atomic publication fail closed.
- Keep consumer build, packaging, signing, hosting, and semantic compatibility outside forkctl.
