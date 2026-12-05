---
name: forkctl
description: >-
  Operate forkctl audited Git/StGit downstream patch stacks: inspect status,
  create/select/edit/refresh/finish patches, run staged or repository checks,
  recover interrupted operations, rebase onto upstream, and publish under an
  exact lease. Use when a repository has a forkctl manifest, FORKCTL_MANIFEST,
  generated patch exports/ledger, or the user mentions forkctl, downstream
  patches, StGit fork maintenance, rebase recovery, or atomic fork publication.
license: MIT
version: 0.1.5
compatibility: Requires forkctl plus supported git and stg executables; a repository-mounted mise `fork` task may provision exact versions.
---

# Forkctl

Treat forkctl as the policy owner for an explicit StGit downstream patch stack. Delegate repository and patch mechanics to `git`, `stg`, and forkctl; do not reimplement or bypass their state.

## Invocation

```sh
mise run fork status
mise run fork check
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

## Establish the repository contract

1. Read repository guidance before changing anything.
2. Determine the supported invocation:
   - Use the mounted invocation above when the repository provides it.
   - Never invoke a PATH-global `forkctl` or `stg`. Never `find` an install dir.
   - If `mise run fork` is gone because a mid-stack refresh popped `mise.toml`,
     run `mise x packslip:victor-software-house/forkctl -- forkctl operation status`
     then `continue` or `abort --yes`. Do not reconstruct the stack by hand.
   - Everyday follow-up is a new top patch. `patch refresh` on a non-top
     patch is refused unless `--rewrite-below` is passed.
   - Parallel work is a worktree plus `init --downstream-branch wip/foo`.
     Two worktrees must not share one lease on the same branch.
   - Repository publish default is `downstream.publish` (`status` shows it).
     Set with `init --publish append` or `contract edit --publish-mode append`.
     One-shot: `publish --rewrite` / `--append` / `--propose` / `--promote`.
3. Respect an explicit `--manifest PATH` or `FORKCTL_MANIFEST`. Do not guess a different manifest when discovery fails.
4. Run `status`, then the complete read-only `check`, before mutation.
   If `status` reports a manifest schema 1 from an earlier forkctl, run `upgrade` once on a clean worktree with no operation in progress.
5. Use `<invocation> --help` and `<invocation> instructions` as the authoritative installed-version contract. Do not invent aliases for rejected commands or fields. `completion SHELL` emits registration for bash, elvish, fish, nu (also `nushell`), powershell (also `pwsh`), and zsh.

If the mounted task is missing (later patch popped `mise.toml`), do **not** call a PATH-global binary:

```sh
mise x packslip:victor-software-house/forkctl -- forkctl operation status
```

The remaining examples use `mise run fork`. Never `stg` or a global `forkctl`.

## Capture a downstream change

The operator chooses patch intent; forkctl never routes changes by filename.

Create a metadata-only patch intent before editing:

```sh
mise run fork patch create PATCH \
  --layer source \
  --purpose 'Why this downstream change exists.' \
  --upstream-status not-submitted \
  --drop-when 'The condition that makes this patch unnecessary.' \
  --scope 'src/**' \
  --scope 'tests/**'
```

For an existing patch, select it instead:

```sh
mise run fork patch select PATCH
```

Then edit normally and use Git's index as the default explicit capture boundary:

```sh
git add -- path/to/file
mise run fork check --staged
mise run fork patch refresh
mise run fork patch finish
```

Rules:

- `check --staged` is read-only and validates the index against the active or explicitly named patch.
- `patch refresh` captures staged content by default and owns StGit targeting, hooks, generated evidence, and bookkeeping refresh.
- Use `patch refresh --all` only when every changed owned path is intended.
- Use repeatable `patch refresh --path PATHSPEC` for explicit path-limited capture.
- Repeat refresh while editing; finish only after the worktree/index is settled.
- If a hook leaves files dirty, refresh and edit stop in phase `checking`: stage the paths the patch owns (such as `mise.lock` after a pin change), restore the others, and run `operation continue`. Remove, disable, enable, and rebase stop in `ready_to_publish`: restore those paths and `publish`. `patch finish` refuses while an operation is in flight.
- Never manually edit generated exports or the generated ledger. Change patch intent through forkctl and let refresh regenerate them.
- Never stash operator work to satisfy a clean-state requirement.

Every command also takes its arguments from a document, so a long `patch create` need not be typed as flags:

- `--input FILE`, or `--input -` for stdin with `--input-format NAME`, also read from `FORKCTL_INPUT` and `FORKCTL_INPUT_FORMAT`; a `.yaml`, `.yml` or `.json` file is read by its extension.
- Keys are long option names and positional ids, and a repeatable option takes a list.
- The command line wins over the environment, the environment over the document, and the document over the default; a key that loses is dropped.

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

`mise run fork patch create --input patch.yaml` then runs as the flags would.

Inspect or update declared intent with `patch show`, `patch list`, and `patch edit`; consult command help for exact metadata and scope flags.

A patch that carries another author's code credits them with a declared commit trailer:

```sh
mise run fork patch edit PATCH --trailer 'Co-authored-by=Name <email>'
```

- `--trailer KEY=VALUE` is repeatable on `patch create` and `patch edit`; trailers follow `Drop-When` in the order given.
- On `patch edit` it replaces the whole list; `--clear-trailers` removes it.
- `check` compares the commit's values for each declared key with the manifest's and ignores keys the patch never declares.

A patch may declare checks that `check` runs after its structural validation, so they gate refresh, finish, rebase, and both hooks:

```sh
mise run fork patch edit PATCH \
  -C 'lint=ast-grep scan --rule .ast-grep/rules/lint.yml {files}' \
  -g 'lint=src/**/*.ts' \
  --check-at lint=patch
```

- `-C NAME=COMMAND` runs through `sh -c` and must exit 0; `{files}` expands to the matched tracked files, shell-quoted.
- `-g NAME=GLOB` is repeatable and defaults to the declaring patch's scope. A check whose globs match no tracked file fails as stale.
- `--check-at NAME=stack|patch` observes the applied stack (the default) or the patch's own commit, in a disposable clone with no origin remote.
- `patch edit --clear-checks` replaces the whole check set before adding the supplied checks.

## Remove or disable a patch

Use forkctl transitions, never raw `stg delete`, `stg pop`, or manual manifest edits:

```sh
mise run fork patch remove PATCH --reason 'Why this patch is permanently obsolete'
mise run fork publish

mise run fork patch disable PATCH --reason 'Why this patch is temporarily excluded'
mise run fork publish
mise run fork patch enable PATCH
mise run fork publish
```

Each transition requires a clean checked stack, creates immutable recovery
evidence, regenerates exports and the ledger, and stops at the ordinary atomic
exact-lease publication gate. A disabled patch is absent from the source tree
but retained in manifest `disabled_patches` with its former commit and recovery
tag. `operation continue` / `operation abort` own conflicts during deletion,
replay, or re-enable. The bookkeeping patch can never be removed or disabled.

## Validate

```sh
mise run fork check                  # complete clean-repository audit
mise run fork check --staged         # index against active patch
mise run fork check --staged --patch PATCH
```

A complete check validates repository state, branch/remotes, base evidence, StGit order, patch scopes and trailers, generated ledger/exports, reconstruction, required text, and any current operation evidence. It does not claim application-level semantic compatibility; run the repository's own tests too.

Do not replace a failing check with raw Git/StGit commands or manual generated-file edits. Fix the typed failure at its owning boundary.

## Handle operations and conflicts

Mutations that can stop partway use one Git-private operation journal:

```sh
mise run fork operation status
mise run fork operation continue
mise run fork operation abort --dry-run
mise run fork operation abort --yes
```

On conflict:

1. Run `operation status` and follow its reported next actions.
2. Resolve the actual Git/StGit conflict without deleting forkctl state or recovery refs.
3. Continue through forkctl so it can regenerate and verify evidence.
4. If abandoning the operation, inspect `abort --dry-run` before confirmed abort.

Do not delete, retarget, recreate, or substitute recovery tags. Do not clear operation files manually.

## Rebase and publish

Rebase and publication are deliberately separate.

```sh
mise run fork rebase --onto refs/heads/main --dry-run
mise run fork rebase --onto refs/heads/main
# review status and the generated range-diff report
mise run fork publish --dry-run
mise run fork publish
```

Rebase requires a clean declared branch, no active patch, no other operation, and a complete passing check. It creates immutable recovery evidence, captures the downstream lease, delegates replay to StGit, records dropped upstream-merged patches, regenerates evidence, and stops before publication.

Publish only when the user explicitly requests remote mutation and the generated report has been reviewed. `publish` uses the repository default mode (`downstream.publish`, shown by `status`):

- `rewrite`, the default, atomically pushes the declared branch and a recovery tag at the overwritten tip under the captured exact lease.
- `append` keeps the previous tip as an ancestor and fast-forwards.
- `propose` pushes `forkctl/proposal/<branch>` under a lease and opens or updates its draft pull request with `gh`; a repeat updates that branch and pull request in place. Do not merge a proposal pull request: from a clone whose `HEAD` is the reviewed candidate, run `publish --promote`. It refuses unless the proposal tree matches `HEAD`. `--proposal` names a branch, tag, or URL other than `forkctl/proposal/<branch>`.

`publish --set-default MODE` persists a mode as the repository default, and publishes too unless it is the only action.

If the remote advanced, rejects atomic push, rejects the tag, or enforces branch policy:

- stop and report the typed failure;
- retain the operation and evidence;
- never retry with plain `--force`, an implicit lease, `+` refspecs, non-atomic pushes, or a provider-policy workaround.

Forkctl does not administer GitHub rulesets or bypass permissions.

## Use the typed API for automation

Pretty output is for operators. Piped output defaults to `tsv`, so pass `--format pretty` or set `FORKCTL_FORMAT=pretty` to read the table in a pipe. Automation uses JSON output or the local one-request API:

```sh
mise run fork status --format json
mise run fork api schema --document bundle
printf '%s' '{"protocol_version":2,"mode":"execute","request":{"command":"check","arguments":{"scope":"repository"}}}' \
  | mise run fork api call
```

JSON is never coloured, whatever `CLICOLOR_FORCE` or `FORCE_COLOR` say, and a parse error under `--format json` is a JSON error on stderr even when the bad argument comes first. Every response, success or error, is the one JSON document on stdout under `--format json` and in `api call`. Keep stdout as exactly one JSON document and treat schema-derived command names, arguments, results, notices, error codes, and details as authoritative. Do not parse pretty tables or error prose.

Use API `mode: "plan"` or CLI `-n` / `--dry-run` / `--preview` for mutation planning; read-only commands reject plan mode. `--no-color` forces colorless human output, and `--quiet` suppresses successful output in `pretty` and in the piped default; it conflicts with `--format json`.

Every long option also reads `FORKCTL_<LONG>`, such as `FORKCTL_FORMAT=json` or `FORKCTL_MANIFEST`. A flag on the command line wins over its variable, and an empty variable counts as unset. Help shows each variable beside its flag.

## Stop conditions

Stop and ask rather than guessing when:

- the requested patch purpose, scope, upstream status, or removal condition is unclear;
- a staged path belongs to no declared patch;
- a mutation would overwrite unrelated dirty work;
- an operation or active patch already exists unexpectedly;
- a rebase target is ambiguous;
- publication, force-with-lease, recovery-tag, or provider-policy intent is not explicit;
- installed help differs from remembered syntax.
