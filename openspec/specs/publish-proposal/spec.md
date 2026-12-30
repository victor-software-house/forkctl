# publish-proposal Specification

## Purpose

Defines how `forkctl publish --propose` pushes a reviewable proposal branch
for the current stack and keeps that branch current across repeated proposals.

## Requirements

### Requirement: Proposal commit shape

`publish --propose` SHALL push to `refs/heads/forkctl/proposal/<downstream branch>`
one commit whose only parent is the fetched downstream tip and whose tree is
the tree of `HEAD`.

#### Scenario: First proposal

- **WHEN** the downstream branch `main` has no proposal branch on `origin` and
  the operator runs `forkctl publish --propose`
- **THEN** `origin` has `refs/heads/forkctl/proposal/main`
- **AND** that commit's parent is the tip of `origin/main`
- **AND** its tree equals `HEAD^{tree}`

### Requirement: Repeated proposals update the branch in place

A later `publish --propose` SHALL replace the existing proposal branch with a new net-tree commit pushed over Smart HTTP `git-receive-pack` via `ctl-git`, without invoking local `git push`.
It SHALL pass `Lease::ExpectOid(tip)` for the remote tip read immediately before the push, or `Lease::ExpectAbsent` when none existed.

#### Scenario: Second proposal after the stack changed

- **WHEN** `origin` already has `refs/heads/forkctl/proposal/main` and the operator runs `forkctl publish --propose` with `GITHUB_TOKEN` set
- **THEN** `publish --propose` pushes the new commit over Smart HTTP with `Lease::ExpectOid` and never invokes `git push`
- **AND** `refs/heads/forkctl/proposal/main` points at a commit whose parent is the downstream tip and whose tree equals `HEAD^{tree}`

#### Scenario: Proposal branch moved between read and push

- **WHEN** another writer moves `refs/heads/forkctl/proposal/main` after ref discovery and before push
- **THEN** `forkctl publish --propose` fails with `remote_advanced` and leaves the other writer's commit on `origin`

### Requirement: Promotion checks the proposal it promotes

`publish --promote` SHALL refuse a proposal whose tree differs from
`HEAD^{tree}` or whose parent differs from the current downstream tip.
When the proposal matches, `publish --promote` SHALL honor the manifest's
configured `downstream.publish` mode: `append` publishes a fast-forward append
bridge without force-pushing, while `rewrite` and `propose` rewrite the
downstream branch.

#### Scenario: Promote after an in-place update

- **WHEN** the operator ran `forkctl publish --propose` twice and then runs
  `forkctl publish --promote` on the same `HEAD`
- **THEN** `origin/main` equals `HEAD`

#### Scenario: Promote in append mode

- **WHEN** `downstream.publish` is `append`, the operator ran
  `forkctl publish --propose`, and then runs `forkctl publish --promote` on a
  remote that rejects non-fast-forward updates
- **THEN** `publish --promote` succeeds with mode `append` and `fast_forward: true`
- **AND** the previous `origin/main` tip is an ancestor of the new `origin/main`
- **AND** `origin/main^{tree}` equals `HEAD^{tree}`

### Requirement: Proposal pull requests target the downstream repository

Every GitHub REST (`X-GitHub-Api-Version: 2026-03-10`) and Smart HTTP call made by `publish --propose` SHALL target the host, owner, and name parsed via `ctl-git`, and the host SHALL be `github.com` or an explicitly configured GitHub Enterprise host (`FORKCTL_GITHUB_HOST`).
Unrecognized URLs or unlisted hosts SHALL fail with `invalid_request` before resolving a token or pushing, with no port or credentials in the error.

#### Scenario: Fork clone with an upstream remote

- **WHEN** `origin` is `git@github.com:example/downstream.git`, the clone also has `upstream`, and `GITHUB_TOKEN` is set
- **THEN** `publish --propose` sends REST and Smart HTTP requests to `example/downstream` on `github.com` and never invokes `gh`

#### Scenario: Unlisted host fails before token resolution

- **WHEN** `origin` is `https://attacker.example.com/example/downstream.git` and `FORKCTL_GITHUB_HOST` does not list `attacker.example.com`
- **THEN** `publish --propose` fails with `invalid_request` before resolving a token or sending any HTTP request

#### Scenario: Local path remote

- **WHEN** the downstream remote URL is `/srv/git/fork.git`
- **THEN** `forkctl publish --propose` fails with `invalid_request` and pushes nothing

#### Scenario: Remote URL with a token

- **WHEN** the downstream remote URL is `https://user:token@gitlab.example.com/group/sub/repo.git`
- **THEN** `forkctl publish --propose` fails with `invalid_request` containing `https://gitlab.example.com/group/sub/repo.git` and not `token`

### Requirement: Pull-request access is checked before the push

`publish --propose` SHALL resolve its GitHub token (`GITHUB_TOKEN`, `GH_TOKEN`, or `FORKCTL_GITHUB_TOKEN_CMD`) and call `GitHubClient::find_open_pr` before pushing.
Missing auth SHALL fail with `github_auth_missing` carrying a pre-filled token creation URL; API failure SHALL fail with `github_api_failed` and push nothing.

#### Scenario: Missing token fails before push

- **WHEN** neither `GITHUB_TOKEN`, `GH_TOKEN`, nor `FORKCTL_GITHUB_TOKEN_CMD` is set
- **THEN** `forkctl --format json publish --propose` fails with `github_auth_missing` containing `https://github.com/settings/tokens/new?`
- **AND** the remote proposal branch is unchanged

#### Scenario: gh cannot see the repository

- **WHEN** `GET /repos/example/downstream/pulls` returns HTTP 404 Not Found for the resolved token
- **THEN** `forkctl publish --propose` exits non-zero with `github_api_failed`
- **AND** the remote proposal branch is unchanged

#### Scenario: gh is not installed

- **WHEN** `PATH` holds `git` and `stg` with no `gh` binary, and `GITHUB_TOKEN` is set
- **THEN** `forkctl publish --propose` succeeds via native GitHub REST and Smart HTTP without invoking `gh`

### Requirement: A pull-request failure after the push is an error

When creating or updating the pull request fails after the proposal branch was pushed, `publish --propose` SHALL fail with `github_api_failed` and `retryable: true`.
The message SHALL name the pushed proposal branch, include the API status and redacted body, and suggest `forkctl publish --propose`.

#### Scenario: Create fails after the push

- **WHEN** no pull request is open and `POST /repos/example/downstream/pulls` returns HTTP 422
- **THEN** `forkctl --format json publish --propose` exits non-zero with code `github_api_failed` and `retryable: true`
- **AND** its message names `forkctl/proposal/main` as pushed

### Requirement: An open proposal pull request is reused

When `find_open_pr` finds an open same-repository pull request from `forkctl/proposal/<branch>` into `<branch>`, `publish --propose` SHALL call `PATCH /repos/{owner}/{repo}/pulls/{number}` and never `POST /pulls`.
Pull requests from another repository SHALL be ignored, and `result.proposal_url` SHALL report the pull request URL.

#### Scenario: Second proposal with an open pull request

- **WHEN** an open same-repository pull request from `forkctl/proposal/main` into `main` exists
- **THEN** `publish --propose` updates it with `PATCH` and reports its URL in `result.proposal_url`

#### Scenario: Same branch name in another repository

- **WHEN** the only open pull request with head `forkctl/proposal/main` comes from another repository
- **THEN** `forkctl publish --propose` creates a new draft pull request via `POST /pulls` for its own branch

### Requirement: The pull request describes the candidate

A created or updated proposal pull request SHALL be a draft. Its title SHALL
name the downstream branch and the short candidate commit. Its body SHALL list
the candidate commit, the downstream tip it replaces, the upstream base
selector and commit, each patch with its layer and purpose, and the command
`mise run fork publish --promote`.

#### Scenario: New pull request text

- **WHEN** the stack has the source patch `source-change` and the operator runs
  `forkctl publish --propose` with no open pull request
- **THEN** `POST /repos/{owner}/{repo}/pulls` receives `draft: true`
- **AND** the title starts with `forkctl: propose main at` and a space
- **AND** the body contains `source-change` and
  `mise run fork publish --promote`

### Requirement: Planning makes no pull-request calls

`publish --propose -n` SHALL plan without resolving a GitHub token, making any GitHub REST request, or pushing over Smart HTTP. Read-only Git ref discovery of the downstream remote is allowed.

#### Scenario: Dry run

- **WHEN** the operator runs `forkctl publish --propose -n` with `GITHUB_TOKEN`, `GH_TOKEN`, and `FORKCTL_GITHUB_TOKEN_CMD` unset
- **THEN** the command succeeds and prints the plan without making any GitHub REST request, Smart HTTP push, or subprocess pull-request call

### Requirement: The local proposal ref follows the remote

`publish --propose` SHALL move the local `refs/heads/forkctl/proposal/<branch>`
only after the remote accepted the proposal push.

#### Scenario: Rejected proposal push

- **WHEN** another writer creates `refs/heads/forkctl/proposal/main` on
  `origin` between forkctl's read and its push, and no local proposal ref
  existed
- **THEN** `forkctl publish --propose` fails
- **AND** `git for-each-ref refs/heads/forkctl/proposal/main` prints nothing
