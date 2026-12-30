# Proposal: Native GitHub REST and Smart HTTP push for `init` and `publish --propose`

Queue row: [FRK-047][tasks].
Depends on `ctl-git` and `ctl-forge` from [ctl-core][ctl-core-repo] (`CTC-096`).

## Motivation

`forkctl` currently runs two remote operations through external binaries that conflict with strict local Git hooks and couple `forkctl` to `gh`:

1. Bootstrap [`init`][init-rs] pushes a missing downstream branch (typically `downstream`) to a non-empty fork via `git push --force-with-lease=refs/heads/<branch>:`.
   A strict local pre-push branch-name hook rejects that new branch name before packets reach GitHub.
   Bootstrap also leaves the repository's default branch pointing at upstream's branch until changed by hand.
2. [`publish --propose`][publish-rs] pushes `refs/heads/forkctl/proposal/<branch>` through `git push` (which also trips local branch-name pre-push hooks when the proposal branch does not yet exist) and shells out to the `gh` binary in four places (`gh pr list`, `gh pr edit`, `gh pr create`, `gh pr view`).

[verctl][verctl-repo] already proved that pushing over Git Smart HTTP v1 (`git-receive-pack`) and calling the GitHub REST API directly eliminates both the `gh` binary dependency and local `git push` hook interference while keeping exact remote leases.

## Changes

1. Adopt `ctl-core` features `git-push`, `forge-blocking`, `forge-github-git`, `forge-github-repos`, and `forge-github-pulls` (`ctl-git` and `ctl-forge`, once released) in [Cargo.toml][cargo-toml].
   `forkctl` compiles only those three GitHub OpenAPI domains (`2026-03-10`) and omits GraphQL (`cynic`) and unrelated domains; fat LTO strips unused operations from final release binaries.
2. Replace `git push` in bootstrap [`init`][init-rs] for GitHub remotes: when `refs/heads/<downstream branch>` is absent, create it via GitHub REST (`POST /repos/{owner}/{repo}/git/refs`) when the base commit already exists on the remote, or push the base commit over `ctl-git` Smart HTTP `git-receive-pack` with `Lease::ExpectAbsent` when it does not.
3. Have bootstrap [`init`][init-rs] set the GitHub repository's `default_branch` to `<downstream branch>` after creating it, with `--no-set-default-branch` (`FORKCTL_NO_SET_DEFAULT_BRANCH`) to opt out.
4. Replace `git push` and every `gh` invocation in [`publish --propose`][publish-rs] and `publish --promote <pr-url>` with `ctl-git` exact-lease Smart HTTP push (`Lease::ExpectAbsent` or `Lease::ExpectOid`) and `ctl-forge` generated GitHub REST pull request calls.
5. Resolve GitHub credentials through `ctl-forge`'s `TokenResolver` (`GITHUB_TOKEN`, else `GH_TOKEN`, else optional `--github-token-cmd` / `FORKCTL_GITHUB_TOKEN_CMD`) with zero secret-manager coupling and no keychain; fail closed with a pre-filled GitHub token creation URL when no token is available.
6. Remove the `gh` runtime dependency from [AGENTS.md][agents], [README.md][readme], [src/cli/skill.rs][skill-rs], and [src/cli/skill/topics.rs][skill-topics].

## Impact

- Protocol version: remains version 3 (`src/protocol.rs`).
  Adds typed `DomainError` codes `github_auth_missing` (`retryable: false`, includes pre-filled token setup URL) and `github_api_failed` (replaces `gh` `subprocess_failed`, keeps `retryable: true` for post-push pull request errors).
- Local bare and non-GitHub remotes in bootstrap `init` retain the existing `git push --force-with-lease` path.
- Affected specs: [bootstrap][spec-bootstrap], [publish-proposal][spec-proposal].

[tasks]: ../../../../tasks.yaml
[cargo-toml]: ../../../../Cargo.toml
[agents]: ../../../../AGENTS.md
[readme]: ../../../../README.md
[init-rs]: ../../../../src/app/init.rs
[publish-rs]: ../../../../src/app/publish.rs
[skill-rs]: ../../../../src/cli/skill.rs
[skill-topics]: ../../../../src/cli/skill/topics.rs
[spec-bootstrap]: ../../../specs/bootstrap/spec.md
[spec-proposal]: ../../../specs/publish-proposal/spec.md
[ctl-core-repo]: https://github.com/victor-software-house/ctl-core/tree/424fdfabce1d567ab9f730792d9b09aa05c712e3
[verctl-repo]: https://github.com/victor-software-house/verctl/tree/a30614bd4f9f638ffec9fb9257be40290a3b6139
