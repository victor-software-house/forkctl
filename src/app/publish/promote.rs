use super::{App, github::GitHubOptions};
use crate::{
    error::{AppError, AppResult as Result, DomainError},
    manifest::PublishMode,
    process::capture,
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
        match (publish_mode, mode) {
            (PublishMode::Append, ExecutionMode::Execute) => {
                self.normalize_append_bridge_head()?;
            }
            (PublishMode::Append, ExecutionMode::Plan)
            | (
                PublishMode::Rewrite | PublishMode::Propose,
                ExecutionMode::Plan | ExecutionMode::Execute,
            ) => {}
        }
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
}
