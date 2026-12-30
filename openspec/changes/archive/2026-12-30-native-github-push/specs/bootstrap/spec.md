# bootstrap Delta Specification

## MODIFIED Requirements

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

## ADDED Requirements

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
