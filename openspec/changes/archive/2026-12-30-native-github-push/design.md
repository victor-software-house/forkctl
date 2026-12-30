# Design: Native GitHub REST and Smart HTTP push in `forkctl`

## Context

`forkctl` owns audited StGit patch stacks ([AGENTS.md][agents]).
Its two branch-creating remote operations (`init` creating `<downstream branch>` and `publish --propose` creating `forkctl/proposal/<branch>`) currently shell out to `git push`, and `publish --propose` / `publish --promote <url>` shell out to `gh` ([`init.rs`][init-rs], [`publish.rs`][publish-rs]).
Once `ctl-core` ships `ctl-git` and `ctl-forge` (`CTC-096`), `forkctl` can enable only `git-push`, `forge-blocking`, and the three GitHub REST domains it uses (`forge-github-git`, `forge-github-repos`, `forge-github-pulls`, targeting GitHub API `2026-03-10`) to perform both operations natively with no `gh` binary and no local `git push` hook interaction.

## Decisions

### 1. Bootstrap `init`: REST `create_ref` first, Smart HTTP fallback, then `set_default_branch`

When the downstream remote URL parses via `ctl_git::parse_remote` and its host is `github.com` (or an explicitly configured GitHub Enterprise host via `--github-host` / `FORKCTL_GITHUB_HOST`):

1. Resolve the GitHub token before any local or remote write.
2. When `refs/heads/<downstream branch>` is absent, check whether the base commit already exists on the downstream repository (`GitHubClient::commit_exists`).
   - On a standard GitHub fork where the base commit came from upstream, the object is already present: create `refs/heads/<downstream branch>` via `POST /repos/{owner}/{repo}/git/refs`.
   - When the base commit is absent on the downstream remote (upstream advanced after the fork, or the remote is empty): push `<base>` to `refs/heads/<downstream branch>` over Smart HTTP `git-receive-pack` using `Lease::ExpectAbsent`.
3. Whenever the repository's `default_branch` differs from `<downstream branch>` (whether bootstrap just created the branch or is retrying after an earlier failed `PATCH`), update `default_branch` via `PATCH /repos/{owner}/{repo}`.

- **Alternative considered:** Passing `-c hook.branch-name.enabled=false` to `git push`. That hardcodes an operator-specific personal hook name inside a public CLI and still cannot set the repository's default branch.
- **Alternative considered:** Requiring operators to create `downstream` manually before running `forkctl init`. That splits bootstrap across two tools and loses single-command idempotence.
- **Override and disable path:** Automatic default-branch update is disabled by `--no-set-default-branch` or `FORKCTL_NO_SET_DEFAULT_BRANCH=1` (useful for parallel worktree branches such as `init --downstream-branch chore/experiment`). Non-GitHub remotes (including local filesystem bare remotes used in lifecycle tests) skip the GitHub path and keep `git push --force-with-lease`.

### 2. Proposals: exact-lease Smart HTTP push and native REST pull requests

Replace `git push` and all four `self.gh(...)` calls in [`publish.rs`][publish-rs] with `ctl-git` and `ctl-forge`:

1. Before pushing, resolve the token and check `GitHubClient::find_open_pr` for head `forkctl/proposal/<branch>` targeting `<branch>` (same repository only).
   Any auth or API error fails closed before creating or pushing the proposal commit.
2. Push the net-tree review commit to `refs/heads/forkctl/proposal/<branch>` via `ctl_git::push_ref` (using `ctl-forge`'s GitHub `x-access-token` credential helper) with `Lease::ExpectOid(tip)` when the remote branch existed or `Lease::ExpectAbsent` when it did not.
   A concurrent writer triggers `PushError::RemoteAdvanced`, mapped to `DomainError::remote_advanced`, leaving local `refs/heads/forkctl/proposal/<branch>` untouched.
3. Update the local proposal ref only after the remote accepts the push, then create (`POST /pulls`, `draft: true`) or update (`PATCH /pulls/{number}`) the draft pull request via `GitHubClient`.
4. In `publish --promote <pr-url>`, parse the pull request URL and read its head commit SHA via `GitHubClient::get_pr_head` instead of `gh pr view`.

- **Alternative considered:** Keeping proposals CI-only. Local unpushed patch stacks do not exist in CI until pushed, so operators still need `forkctl publish --propose` to work locally without weakening local branch-name hooks.
- **Alternative considered:** Renaming `forkctl/proposal/<branch>` to match `<type>/<slug>`. That breaks the proposal branch contract and does not remove the `gh` binary dependency or let proposals run as a bot identity cleanly.

### 3. Token resolution with zero secret-manager coupling

Delegate token resolution to `ctl_forge::TokenResolver`:

1. `GITHUB_TOKEN`, else `GH_TOKEN` (same contract as `verctl` and GitHub Actions).
2. Optional `--github-token-cmd` / `FORKCTL_GITHUB_TOKEN_CMD` command (executed directly via `shell-words`, never through a shell, only when env vars are unset).
3. On missing token, return `DomainError::github_auth_missing` carrying the pre-filled classic token URL (`scopes=repo,workflow`, `description=forkctl`) and naming `GITHUB_TOKEN`, `GH_TOKEN`, and `FORKCTL_GITHUB_TOKEN_CMD`.

- **Alternative considered:** Reading `fnox` or 1Password directly, or adding macOS Keychain storage. Coupling a public CLI to a personal secret manager violates repository boundaries, and keychain integration is deferred until `ctl-core` owns a cross-platform credential store.
- **Override and disable path:** Setting `GITHUB_TOKEN` or `GH_TOKEN` always overrides `FORKCTL_GITHUB_TOKEN_CMD`; leaving `FORKCTL_GITHUB_TOKEN_CMD` unset disables command execution entirely. Plan mode (`-n`) performs zero token lookups and zero network calls.

### 4. Keep `publish` (`rewrite`, `append`, `promote`) on local `git push`

`publish` in `rewrite`, `append`, and `promote` modes updates the already-existing `<downstream branch>` (plus recovery tags).
Because that branch already exists on the remote, local new-branch hooks never fire, and keeping local `git push` preserves signed commits, SSH transport, and repository pre-push hooks (`forkctl check -q`).

## Risks and Trade-offs

- **Token permissions:** Creating refs, pushing workflow files, and setting `default_branch` require `repo` and `workflow` scopes (classic token) or `Contents: write`, `Workflows: write`, `Pull requests: write`, and `Administration: write` (fine-grained token / App). When `--no-set-default-branch` is passed, `Administration: write` is not needed; a 403 on `set_default_branch` reports the exact missing permission and names `--no-set-default-branch`.
- **Non-GitHub remotes for `publish --propose`:** Remains rejected with `invalid_request`, matching the existing spec.

[agents]: ../../../../AGENTS.md
[init-rs]: ../../../../src/app/init.rs
[publish-rs]: ../../../../src/app/publish.rs
