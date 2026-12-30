# Tasks: Native GitHub REST and Smart HTTP push in `forkctl`

Queue row: [FRK-047][tasks].
Blocked on `ctl-core` releasing `ctl-git` and `ctl-forge` (`CTC-096`).
Compile, format, lint, and test commands run on the build host.

## 1. Adopt `ctl-git`, `ctl-forge`, and auth flags

- [x] 1.1 Bump `ctl-core` in [Cargo.toml][cargo-toml] to the release that ships `ctl-git` and `ctl-forge` and enable `git-push`, `forge-blocking`, `forge-github-git`, `forge-github-repos`, and `forge-github-pulls` (keeping `forge-github-graphql` and other domains disabled).
  Verify: `cargo check --locked` passes and `cargo tree` excludes `cynic` and unused GitHub domains on the build host.
- [x] 1.2 Add `--github-token-cmd` (`FORKCTL_GITHUB_TOKEN_CMD`), `--github-host` (`FORKCTL_GITHUB_HOST`), and `--no-set-default-branch` (`FORKCTL_NO_SET_DEFAULT_BRANCH`) to `src/cli.rs` and `src/protocol.rs`, plus `github_auth_missing` and `github_api_failed` error variants in `src/error.rs`; on GitHub-native paths (`publish --propose` and `publish --promote <pr-url>`), reject hosts outside `github.com` and the configured host with `invalid_request` before token resolution (promote without a PR URL and `init` on unlisted hosts keep `git push` without token lookup).
  Verify: CLI parser, host allowlist, and JSON schema tests pass (`cargo nextest run`).

## 2. Bootstrap `init` on GitHub remotes

- [x] 2.1 Update [`src/app/init.rs`][init-rs] so missing downstream branches on GitHub remotes use `GitHubClient::commit_exists` + `create_ref` (or Smart HTTP `push_ref` with `Lease::ExpectAbsent` when the base commit is absent remotely) and then `set_default_branch` unless `--no-set-default-branch` is set, keeping `git push` for non-GitHub remotes.
  Verify: `wiremock` integration tests cover existing base commit (`POST /git/refs`), missing base commit (Smart HTTP), default-branch update, `--no-set-default-branch`, non-GitHub/unlisted host falling back to `git push` without token lookup, missing-token error with pre-filled URL, and plan-mode zero-network execution.

## 3. Proposals and promote without `gh` or `git push`

- [x] 3.1 Update [`src/app/publish.rs`][publish-rs] to remove `self.gh(...)` and `git push` from `publish_propose` and `proposal_pr_head`, replacing them with `ctl-forge` `find_open_pr`, `ctl-git` exact-lease Smart HTTP `push_ref`, and `ctl-forge` `create_pr`/`update_pr`/`get_pr_head`.
  Verify: integration tests run with `PATH` containing no `gh` binary and prove first proposal, repeated in-place update, concurrent `remote_advanced` refusal, unlisted host rejected before token resolution, post-push retryable `github_api_failed`, missing-token URL error, and `publish --promote <pr-url>`.
- [x] 3.2 Delete the duplicate remote-URL parser in `src/proposal.rs` in favour of `ctl-git`'s `parse_remote` and `redact_userinfo`.
  Verify: all URL parsing and redaction unit tests pass against `ctl-git`.

## 4. Operator surfaces and release prep

- [x] 4.1 Update [AGENTS.md][agents], [README.md][readme], [src/cli/skill.rs][skill-rs], and [src/cli/skill/topics.rs][skill-topics] to remove `gh` requirements and document `GITHUB_TOKEN`, `GH_TOKEN`, `FORKCTL_GITHUB_TOKEN_CMD`, `FORKCTL_GITHUB_HOST`, and `--no-set-default-branch`, update snapshots if changed, and add a `.changeset/` fragment.
  Verify: `mise run verify`, `mise run test:isolated`, `mise run q check`, and `openspec validate native-github-push --strict` pass.

[tasks]: ../../../../tasks.yaml
[cargo-toml]: ../../../../Cargo.toml
[agents]: ../../../../AGENTS.md
[readme]: ../../../../README.md
[init-rs]: ../../../../src/app/init.rs
[publish-rs]: ../../../../src/app/publish.rs
[skill-rs]: ../../../../src/cli/skill.rs
[skill-topics]: ../../../../src/cli/skill/topics.rs
