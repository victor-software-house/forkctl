use super::{
    App,
    github::{self, GitHubOptions},
};
use crate::{
    error::{AppError, AppResult as Result, DomainError},
    manifest::PublishMode,
    process::{capture, run},
    protocol::{CommandResult, ExecutionMode, PublishArgs},
};

impl App {
    pub(super) fn publish_promote(
        &self,
        args: &PublishArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        let publish_mode = match self.manifest()?.downstream.publish {
            PublishMode::Append => PublishMode::Append,
            PublishMode::Rewrite | PublishMode::Propose => PublishMode::Rewrite,
        };
        let publication = self.preflight_publication(publish_mode)?;
        let (proposal_branch, review) = match args.proposal.as_deref() {
            Some(url) if url.contains("://") => {
                let github_options = GitHubOptions {
                    token_cmd: args.github_token_cmd.as_deref(),
                    host: args.github_host.as_deref(),
                };
                self.proposal_pr_head(url, github_options)?
            }
            proposal => {
                let proposal_branch = proposal
                    .map(ToOwned::to_owned)
                    .unwrap_or(self.proposal_branch()?);
                let review = capture(
                    &self.repo,
                    "git",
                    ["rev-parse", &format!("{proposal_branch}^{{commit}}")],
                )
                .or_else(|_| {
                    capture(
                        &self.repo,
                        "git",
                        [
                            "rev-parse",
                            &format!(
                                "refs/remotes/{}/{proposal_branch}",
                                self.manifest()?.downstream.remote
                            ),
                        ],
                    )
                })?;
                (proposal_branch, review)
            }
        };
        let review_tree = capture(
            &self.repo,
            "git",
            ["rev-parse", &format!("{review}^{{tree}}")],
        )?;
        let head_tree = capture(&self.repo, "git", ["rev-parse", "HEAD^{tree}"])?;
        if review_tree != head_tree {
            return Err(AppError::internal_message(format!(
                "proposal {proposal_branch} tree {review_tree} does not match HEAD {head_tree}; check out the candidate stack first"
            )));
        }
        let parent = capture(&self.repo, "git", ["rev-parse", &format!("{review}^")])?;
        if parent == publication.result.expected_lease {
            match publish_mode {
                PublishMode::Append => self.publish_append(mode),
                PublishMode::Rewrite | PublishMode::Propose => self.publish_rewrite(mode),
            }
        } else {
            Err(DomainError::remote_advanced(
                self.manifest()?.downstream.remote.clone(),
                self.downstream_ref()?,
                parent,
                publication.result.expected_lease,
            )
            .into())
        }
    }

    /// The head branch and commit of a proposal pull request in the
    /// downstream repository, fetched from the downstream remote. The commit
    /// the GitHub API reports must be the one fetched, so a proposal updated in
    /// between is never promoted unread.
    fn proposal_pr_head(
        &self,
        url: &str,
        github_options: GitHubOptions<'_>,
    ) -> Result<(String, String)> {
        let remote = self.manifest()?.downstream.remote.clone();
        let github_repo = self.downstream_github_repo(
            &remote,
            github_options.host,
            "publish --promote reads pull requests there",
        )?;
        let repo_prefix = format!(
            "{}/{}/{}",
            github_repo.host, github_repo.owner, github_repo.name
        );
        let number_str = url
            .strip_prefix("https://")
            // GitHub ignores the case of hosts, owners, and repository names.
            .and_then(|rest| {
                let (repo, rest) = rest.split_at_checked(repo_prefix.len())?;
                repo.eq_ignore_ascii_case(&repo_prefix).then_some(rest)
            })
            .and_then(|rest| rest.strip_prefix("/pull/"))
            .filter(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| {
                DomainError::invalid_request(format!(
                    "--proposal {url} is not a pull request URL of the downstream repository https://{repo_prefix}"
                ))
            })?;
        let number: u64 = number_str.parse().map_err(|_parse_err| {
            DomainError::invalid_request(format!(
                "--proposal {url} has an out-of-range pull request number"
            ))
        })?;
        let client = github::build_client(&github_repo, github_options)?;
        let runner = github::blocking_runner()?;
        let head = github::get_pr_head(&runner, &client, &github_repo, number)?;
        let target_full_name = github_repo.slug();
        let is_same_repo = head
            .head_repo_full_name
            .as_deref()
            .is_some_and(|full_name| full_name.eq_ignore_ascii_case(&target_full_name));
        if !is_same_repo {
            return Err(DomainError::invalid_request(format!(
                "pull request {url} comes from another repository; promote only a proposal pushed to {remote}"
            ))
            .into());
        }
        run(
            &self.repo,
            "git",
            [
                "fetch",
                "--no-tags",
                &remote,
                &format!("refs/heads/{}", head.head_ref),
            ],
        )?;
        let fetched = capture(&self.repo, "git", ["rev-parse", "FETCH_HEAD^{commit}"])?;
        if fetched == head.head_sha {
            Ok((head.head_ref, fetched))
        } else {
            Err(DomainError::invalid_request(format!(
                "proposal {} moved to {fetched} after pull request {url} reported {}; review it, then promote again",
                head.head_ref, head.head_sha
            ))
            .into())
        }
    }
}
