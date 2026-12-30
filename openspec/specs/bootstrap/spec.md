# bootstrap Specification

## Purpose

Defines how `forkctl init` without a manifest turns a clone at its upstream
base into a downstream stack with a bookkeeping patch, tracking, and a
downstream branch.

## Requirements

### Requirement: Bootstrap captures untracked bookkeeping files

Bootstrap `init` SHALL add every untracked file that matches the bookkeeping
patch scope to the bookkeeping patch. The manifest path, the ledger path, and
everything under the exports directory are excluded, because bootstrap writes
them; an untracked file at any of those paths SHALL refuse. It SHALL fail with `dirty_worktree`
before any mutation when a staged change, an unstaged change, or an untracked
file outside that scope exists, and the error SHALL list only those paths.

#### Scenario: Untracked mise configuration

- **WHEN** the only change in the clone is an untracked `mise.toml` and the
  operator runs `forkctl init ... --bookkeeping-path mise.toml`
- **THEN** the command succeeds
- **AND** `git ls-files --error-unmatch mise.toml` succeeds
- **AND** the worktree is clean

#### Scenario: Unrelated untracked file

- **WHEN** the clone has an untracked `mise.toml` and an untracked `notes.txt`,
  and `notes.txt` matches no bookkeeping scope
- **THEN** `forkctl init ...` fails with `dirty_worktree` whose paths are
  exactly `["notes.txt"]`
- **AND** no manifest file exists and the downstream remote is unchanged

#### Scenario: Untracked ledger

- **WHEN** the clone has an untracked `PATCHES.md` and the ledger is `PATCHES.md`
- **THEN** `forkctl init ...` fails with `dirty_worktree` naming `PATCHES.md`
- **AND** `PATCHES.md` keeps its content

### Requirement: Bootstrap creates a missing downstream branch at the base

When `refs/heads/<downstream branch>` is absent on a GitHub remote, bootstrap `init` SHALL create it via GitHub REST when `<base>` exists remotely, or via Smart HTTP `git-receive-pack` with `Lease::ExpectAbsent` otherwise.
Non-GitHub remotes SHALL keep `git push --force-with-lease=refs/heads/<downstream branch>:`.
When the branch exists, bootstrap SHALL not push.

#### Scenario: GitHub fork with base commit already on remote

- **WHEN** `origin` is `git@github.com:example/fork.git`, `refs/heads/downstream` is absent, `<base>` exists on `origin`, and `GITHUB_TOKEN` is set
- **THEN** bootstrap `init` creates `refs/heads/downstream` at `<base>` via `POST /repos/example/fork/git/refs` without invoking `git push`

#### Scenario: GitHub remote missing the base commit

- **WHEN** `origin` is `git@github.com:example/fork.git`, `refs/heads/downstream` is absent, `<base>` does not exist on `origin`, and `GITHUB_TOKEN` is set
- **THEN** bootstrap `init` pushes `<base>` to `refs/heads/downstream` over Smart HTTP `git-receive-pack` with `Lease::ExpectAbsent` without invoking `git push`

#### Scenario: Empty downstream remote

- **WHEN** `origin` is a local bare remote with no `refs/heads/main` and the operator runs `forkctl init ... --downstream-remote origin --downstream-branch main`
- **THEN** `git ls-remote origin refs/heads/main` names the base commit

#### Scenario: Dry run

- **WHEN** the operator runs `forkctl --format json init ... -n` on a GitHub remote with `GITHUB_TOKEN` unset
- **THEN** `result.ref_updates` is exactly `["<base> -> origin refs/heads/main (create)"]`
- **AND** `origin` still has no `refs/heads/main`, no GitHub REST request or push is sent, and no token error is raised

### Requirement: Bootstrap sets downstream tracking

Bootstrap `init` SHALL set the upstream of the downstream branch to
`<downstream remote>/<downstream branch>`, whatever it tracked before, so the
next `patch refresh` and `publish` need no manual step.

#### Scenario: Fresh upstream clone

- **WHEN** `main` tracks `upstream/main` and the operator runs bootstrap
  `forkctl init`
- **THEN** `git rev-parse --abbrev-ref @{upstream}` prints `origin/main`
- **AND** the next `forkctl patch refresh` succeeds
- **AND** the next `forkctl publish` is a fast-forward

### Requirement: Missing tracking names its fix

A command that requires the declared branch SHALL fail with `invalid_request`
when the branch tracks nothing or the wrong ref, and SHALL suggest
`git branch --set-upstream-to=<remote>/<branch> <branch>`.

#### Scenario: Unset upstream

- **WHEN** the operator runs `git branch --unset-upstream` and then
  `forkctl --format json check`
- **THEN** the error message is
  `branch main tracks no upstream, expected origin/main`
- **AND** `error.suggested_command` is
  `git branch --set-upstream-to=origin/main main`

### Requirement: Bootstrap accepts a base outside the upstream branch

Bootstrap `init` SHALL record the canonical base as the merge base of the
selected base and the fetched upstream branch. Before it pushes, writes the
manifest, or creates StGit state, it SHALL fail with `check_failed` when the
diff from that canonical base to the selected base touches a path outside
`--allow-base`, in both execute and plan mode.

#### Scenario: Release tag off the upstream branch

- **WHEN** upstream tag `v1.0.0` is a commit changing `VERSION` on top of
  upstream `refs/heads/main`, no upstream branch contains it, and the operator
  runs `forkctl init ... --upstream-ref refs/heads/main --base refs/tags/v1.0.0 --allow-base VERSION`
  from a clone at `v1.0.0`
- **THEN** the command succeeds
- **AND** `forkctl --format json check` reports `result.canonical_base` equal
  to the upstream `main` commit and `result.stack_base` equal to the tag commit

#### Scenario: Release drift not allowed

- **WHEN** the operator runs the same `forkctl --format json init` without
  `--allow-base VERSION`
- **THEN** it fails with `check_failed` whose message contains
  `pre-stack drift is outside scope: VERSION`
- **AND** no manifest file exists and `origin` has no `refs/heads/main`

#### Scenario: Upstream branch never fetched

- **WHEN** the clone has no `refs/remotes/upstream/main`
- **THEN** bootstrap fetches it and succeeds as in the first scenario

#### Scenario: Rebase onto the next release tag

- **WHEN** upstream `main` advances and tag `v1.1.0` is cut off it the same
  way, and the operator runs `forkctl rebase --onto refs/tags/v1.1.0`
- **THEN** `forkctl --format json check` reports the new `main` commit as
  `result.canonical_base` and the `v1.1.0` commit as `result.stack_base`

### Requirement: Bootstrap sets the default branch on GitHub

When the downstream remote is on `github.com` (or an explicitly configured GitHub Enterprise host) and its `default_branch` differs from `<downstream branch>`, bootstrap `init` SHALL set `default_branch` to `<downstream branch>` via `PATCH /repos/{owner}/{repo}`.
`--no-set-default-branch` or `FORKCTL_NO_SET_DEFAULT_BRANCH=1` SHALL skip it.

#### Scenario: Default branch updated after creating downstream

- **WHEN** bootstrap `init` creates `refs/heads/downstream` on `github.com/example/fork` without `--no-set-default-branch`
- **THEN** `PATCH /repos/example/fork` sets `default_branch` to `"downstream"`

#### Scenario: Re-running bootstrap after a failed default-branch update

- **WHEN** an earlier bootstrap created `refs/heads/downstream` on `github.com/example/fork` but `PATCH /repos/example/fork` failed, and the operator reruns bootstrap `init` with a token that has permission
- **THEN** bootstrap skips branch creation because `refs/heads/downstream` exists
- **AND** `PATCH /repos/example/fork` updates `default_branch` to `"downstream"`

#### Scenario: Opting out for a parallel worktree branch

- **WHEN** the operator runs `forkctl init ... --downstream-branch chore/trial --no-set-default-branch`
- **THEN** `refs/heads/chore/trial` is created
- **AND** `PATCH /repos/example/fork` is not called

### Requirement: Missing GitHub token fails closed with setup URL

When bootstrap `init` must create a missing branch on a GitHub remote and neither `GITHUB_TOKEN`, `GH_TOKEN`, nor `FORKCTL_GITHUB_TOKEN_CMD` yields a token, `init` SHALL fail with `github_auth_missing` before writing local state and SHALL include a pre-filled GitHub token creation URL.

#### Scenario: No token configured on GitHub bootstrap

- **WHEN** `origin` is `git@github.com:example/fork.git`, `refs/heads/downstream` is absent, and no token env var or command is set
- **THEN** `forkctl --format json init ...` fails with `github_auth_missing` whose message contains `https://github.com/settings/tokens/new?`
- **AND** no manifest or StGit state is written
