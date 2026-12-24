use ctl_core::git::gix::ObjectId;
use ctl_core::git::{Lease, RemoteRepo};

use super::check::ActivePatchRule;
use super::github::{self, GitHubOptions, ProposalPrSpec, SmartHttpPush};
use super::{App, recovery_id};
use crate::error::{AppError, AppResult as Result, DomainError, InternalResultExt as _};
use crate::manifest::{PublishMode, RecoveryEvidence};
use crate::manifest_edit::ManifestEdit;
use crate::process::{capture, run, run_operator, succeeds};
use crate::proposal;
use crate::protocol::{CommandResult, ExecutionMode, MutationPlan, PublishArgs, PublishResult};

const READY_TO_PUBLISH: &str = "ready_to_publish";

struct Publication {
    head: String,
    remote_sha: String,
    downstream_ref: String,
    lease: String,
    branch_refspec: String,
    fast_forward: bool,
    remote_append: bool,
    operation_recovery: Option<RecoveryEvidence>,
    prepared_recovery: Option<RecoveryEvidence>,
    overwritten_tip: Option<String>,
    clears_operation: bool,
}

impl App {
    pub(crate) fn publish(
        &mut self,
        args: &PublishArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        if args.promote && args.mode.is_some() {
            return Err(DomainError::invalid_request(
                "publish --promote cannot be combined with --rewrite, --append, or --propose",
            )
            .into());
        }
        if let Some(default) = args.set_default {
            self.persist_publish_mode(default, mode)?;
            if args.mode.is_none() && !args.promote {
                return self.publish_default_updated(default, mode);
            }
        }
        if args.promote {
            return self.publish_promote(args, mode);
        }
        match args.mode.unwrap_or(self.manifest()?.downstream.publish) {
            PublishMode::Rewrite => self.publish_rewrite(mode),
            PublishMode::Append => self.publish_append(mode),
            PublishMode::Propose => self.publish_propose(args, mode),
        }
    }

    fn persist_publish_mode(&mut self, publish: PublishMode, mode: ExecutionMode) -> Result<()> {
        self.require_clean()?;
        self.require_declared_branch()?;
        if let Some(active) = self.read_active()? {
            return Err(DomainError::active_patch_exists(active.name().to_owned()).into());
        }
        if mode == ExecutionMode::Plan {
            return Ok(());
        }
        let edits = [ManifestEdit::SetPublishMode(publish)];
        self.manifest()?
            .edited(&edits)
            .validate(&self.repo, &self.manifest_path)
            .map_err(|error| DomainError::invalid_request(error.to_string()))?;
        self.edit_manifest(edits)?;
        self.write_manifest()?;
        let ledger = self.write_ledger()?;
        self.refresh_bookkeeping(&[self.manifest_path.clone(), ledger])?;
        Ok(())
    }

    fn publish_default_updated(
        &self,
        publish: PublishMode,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "publish".into(),
                reads: vec![self.manifest_path.display().to_string()],
                writes: vec![self.manifest_path.display().to_string()],
                hooks: vec!["bookkeeping refresh".into()],
                ref_updates: Vec::new(),
                paths: Vec::new(),
                requires_confirmation: false,
            }));
        }
        let head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        Ok(CommandResult::Publish(PublishResult {
            branch: self.manifest()?.downstream.branch.clone(),
            head,
            already_published: true,
            fast_forward: true,
            mode: publish,
            recovery_tags: Vec::new(),
            pushed_refs: Vec::new(),
            expected_lease: String::new(),
            proposal_branch: None,
            proposal_url: None,
        }))
    }

    fn publish_rewrite(&self, mode: ExecutionMode) -> Result<CommandResult> {
        let publication = self.preflight_publication(PublishMode::Rewrite)?;
        if publication.remote_sha == publication.head
            && (!publication.clears_operation
                || self.operation_recovery_is_published(&publication)?)
        {
            return self.already_published(&publication, PublishMode::Rewrite, mode);
        }
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(publication_plan(&publication)));
        }
        self.execute_publication(&publication, PublishMode::Rewrite)
    }

    fn publish_append(&self, mode: ExecutionMode) -> Result<CommandResult> {
        if mode == ExecutionMode::Execute {
            self.normalize_append_bridge_head()?;
        }
        let mut publication = self.preflight_publication(PublishMode::Append)?;
        let remote_has_append = publication.remote_append;
        let append_bridge = !publication.fast_forward;
        if append_bridge {
            publication.prepared_recovery = None;
            publication.overwritten_tip = None;
        }
        if remote_has_append {
            publication.head.clone_from(&publication.remote_sha);
            publication.branch_refspec =
                format!("{}:{}", publication.remote_sha, publication.downstream_ref);
            publication.fast_forward = true;
        }
        if publication.remote_sha == publication.head
            && (!publication.clears_operation
                || self.operation_recovery_is_published(&publication)?)
        {
            return self.already_published(&publication, PublishMode::Append, mode);
        }
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(publication_plan(&publication)));
        }
        if remote_has_append {
            return self.execute_publication(&publication, PublishMode::Append);
        }
        let stack_tip = publication.head.clone();
        if append_bridge {
            let short = publication
                .remote_sha
                .get(..12)
                .unwrap_or(&publication.remote_sha);
            let message = format!("forkctl: keep published history {short}");
            run(
                &self.repo,
                "git",
                [
                    "merge",
                    "-s",
                    "ours",
                    "--no-ff",
                    "-m",
                    &message,
                    &publication.remote_sha,
                ],
            )?;
            publication.head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
            publication.branch_refspec = format!("HEAD:{}", publication.downstream_ref);
            publication.fast_forward = true;
        }
        let result = self.execute_publication(&publication, PublishMode::Append);
        if !append_bridge {
            return result;
        }
        let restored = run(&self.repo, "git", ["reset", "--soft", &stack_tip]);
        match (result, restored) {
            (Ok(result), Ok(())) => Ok(result),
            (Ok(_), Err(restoration_error)) => Err(restoration_error),
            (Err(publication_error), Ok(())) => Err(publication_error),
            (Err(publication_error), Err(restoration_error)) => {
                if let AppError::Domain {
                    error: publication,
                    causes: _,
                } = &publication_error
                {
                    return Err(DomainError::publication_restoration_failed(
                        publication,
                        &restoration_error,
                    )
                    .into());
                }
                Err(publication_error.context(format!(
                    "append publication also failed to restore local stack {stack_tip}: {restoration_error:#}"
                )))
            }
        }
    }

    fn proposal_branch(&self) -> Result<String> {
        Ok(format!(
            "forkctl/proposal/{}",
            self.manifest()?.downstream.branch
        ))
    }

    fn resolve_proposal_lease(&self, remote: &str, local_ref: &str) -> Result<Lease> {
        let Some(tip) = self.remote_ref_sha_if_present(remote, local_ref)? else {
            return Ok(Lease::ExpectAbsent);
        };
        let oid = ObjectId::from_hex(tip.as_bytes()).map_err(|error| {
            DomainError::invalid_request(format!("invalid remote proposal OID {tip}: {error}"))
        })?;
        Ok(Lease::ExpectOid(oid))
    }

    fn publish_propose(&self, args: &PublishArgs, mode: ExecutionMode) -> Result<CommandResult> {
        let publication = self.preflight_publication(PublishMode::Propose)?;
        if publication.remote_sha == publication.head {
            return self.already_published(&publication, PublishMode::Propose, mode);
        }
        let proposal_branch = self.proposal_branch()?;
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "publish".into(),
                reads: vec![publication.head.clone(), publication.remote_sha],
                writes: Vec::new(),
                hooks: Vec::new(),
                ref_updates: vec![format!("HEAD^{{tree}} -> refs/heads/{proposal_branch}")],
                paths: Vec::new(),
                requires_confirmation: false,
            }));
        }
        let remote = self.manifest()?.downstream.remote.clone();
        let branch = self.manifest()?.downstream.branch.clone();
        let github_options = GitHubOptions {
            token_cmd: args.github_token_cmd.as_deref(),
            host: args.github_host.as_deref(),
        };
        // Host validation, token resolution, and open-PR check run before
        // creating the proposal commit or pushing.
        let github_repo = self.downstream_github_repo(
            &remote,
            github_options.host,
            "publish --propose opens its pull request there",
        )?;
        let client = github::build_client(&github_repo, github_options)?;
        let runner = github::blocking_runner()?;
        let open_pull_request =
            github::find_open_pr(&runner, &client, &github_repo, &proposal_branch, &branch)?;
        let head_tree = capture(&self.repo, "git", ["rev-parse", "HEAD^{tree}"])?;
        let review = capture(
            &self.repo,
            "git",
            [
                "commit-tree",
                &head_tree,
                "-p",
                &publication.remote_sha,
                "-m",
                "forkctl: proposal of net tree",
            ],
        )?;
        let local_ref = format!("refs/heads/{proposal_branch}");
        let lease = self.resolve_proposal_lease(&remote, &local_ref)?;
        let pushed_ref = format!("{review}:{local_ref}");
        github::push_ref_smart_http(
            SmartHttpPush {
                repo_dir: &self.repo,
                remote_name: &remote,
                target: &github_repo,
                ref_name: &local_ref,
                new_oid_hex: &review,
                lease,
                options: github_options,
            },
            client.token(),
        )?;
        // The local proposal ref moves only after the remote accepted the
        // proposal, so a rejected push never leaves an unreviewed
        // commit where `--promote` looks first. Every step after the
        // accepted push reports that the branch was pushed.
        let after_push = || -> Result<String> {
            run(&self.repo, "git", ["update-ref", &local_ref, &review])?;
            let text =
                proposal::render(self.manifest()?, &publication.head, &publication.remote_sha)
                    .internal("render the proposal pull request")?;
            github::upsert_proposal_pr(
                &runner,
                &client,
                ProposalPrSpec {
                    target: &github_repo,
                    existing: open_pull_request.as_ref(),
                    head_branch: &proposal_branch,
                    base_branch: &branch,
                    title: &text.title,
                    body: &text.body,
                },
            )
        };
        let proposal_url = after_push().map_err(|error| match error {
            AppError::Domain { error, causes: _ } => {
                error.after_proposal_push(&proposal_branch).into()
            }
            AppError::Internal(_) => {
                error.context(format!("proposal branch {proposal_branch} was pushed"))
            }
        })?;
        Ok(CommandResult::Publish(PublishResult {
            branch,
            head: review,
            already_published: false,
            fast_forward: false,
            mode: PublishMode::Propose,
            recovery_tags: Vec::new(),
            pushed_refs: vec![pushed_ref],
            expected_lease: publication.remote_sha,
            proposal_branch: Some(proposal_branch),
            proposal_url: Some(proposal_url),
        }))
    }

    fn downstream_github_repo(
        &self,
        remote: &str,
        allowed_host: Option<&str>,
        context: &str,
    ) -> Result<RemoteRepo> {
        let url = capture(
            &self.repo,
            "git",
            ["config", "--get", &format!("remote.{remote}.url")],
        )?;
        github::require_allowed_remote(remote, &url, allowed_host, context)
    }

    fn publish_promote(&self, args: &PublishArgs, mode: ExecutionMode) -> Result<CommandResult> {
        let publication = self.preflight_publication(PublishMode::Rewrite)?;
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
        if parent != publication.remote_sha {
            return Err(DomainError::remote_advanced(
                self.manifest()?.downstream.remote.clone(),
                self.downstream_ref()?,
                parent,
                publication.remote_sha,
            )
            .into());
        }
        self.publish_rewrite(mode)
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
        if fetched != head.head_sha {
            return Err(DomainError::invalid_request(format!(
                "proposal {} moved to {fetched} after pull request {url} reported {}; review it, then promote again",
                head.head_ref, head.head_sha
            ))
            .into());
        }
        Ok((head.head_ref, fetched))
    }

    fn preflight_publication(&self, publish_mode: PublishMode) -> Result<Publication> {
        self.require_clean()?;
        self.require_declared_branch()?;
        self.require_no_active_patch()?;
        self.check_repository(ActivePatchRule::Forbid)?;

        let head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        let operation = self.read_operation()?;
        if let Some(operation) = &operation {
            if operation.phase != READY_TO_PUBLISH {
                return Err(DomainError::operation_conflict(
                    format!(
                        "operation {} is in phase {} and is not ready to publish",
                        operation.id, operation.phase
                    ),
                    Some(operation),
                )
                .into());
            }
            if operation.new_tip.as_deref() != Some(head.as_str()) {
                return Err(AppError::internal_message(
                    "operation does not describe current HEAD",
                ));
            }
            self.check_operation(operation)?;
        }

        let downstream_ref = self.downstream_ref()?;
        let remote_sha = self.downstream_sha()?;
        let fast_forward = remote_sha == head || self.is_ancestor(&remote_sha, &head)?;
        let expected_remote = if fast_forward {
            None
        } else {
            Some(match &operation {
                Some(operation) => operation.expected_remote_sha.clone(),
                None => self.downstream_tracking_sha()?,
            })
        };
        let remote_append = if publish_mode == PublishMode::Append
            && succeeds(
                &self.repo,
                "git",
                ["cat-file", "-e", &format!("{remote_sha}^{{commit}}")],
            )? {
            match (self.append_bridge_parents(&remote_sha)?, &expected_remote) {
                (Some((stack_tip, previous_tip)), Some(expected)) => {
                    stack_tip == head
                        && (previous_tip == *expected
                            || (operation.is_none() && remote_sha == *expected))
                }
                _ => false,
            }
        } else {
            false
        };
        if let Some(expected) = expected_remote
            && !remote_append
            && expected != remote_sha
        {
            return Err(DomainError::remote_advanced(
                self.manifest()?.downstream.remote.clone(),
                downstream_ref,
                expected,
                remote_sha,
            )
            .into());
        }
        let (operation_recovery, prepared_recovery, overwritten_tip) =
            operation.as_ref().map_or_else(
                || (None, None, (!fast_forward).then(|| remote_sha.clone())),
                |operation| {
                    (
                        Some(operation.recovery.clone()),
                        operation.publication_recovery.clone(),
                        (operation.recovery.old_tip != operation.expected_remote_sha)
                            .then(|| operation.expected_remote_sha.clone()),
                    )
                },
            );
        if let Some(recovery) = &prepared_recovery
            && overwritten_tip.as_deref() != Some(recovery.old_tip.as_str())
        {
            return Err(AppError::internal_message(
                "publication recovery does not preserve the expected remote tip",
            ));
        }
        Ok(Publication {
            head,
            lease: format!("--force-with-lease={downstream_ref}:{remote_sha}"),
            branch_refspec: format!("HEAD:{downstream_ref}"),
            remote_sha,
            downstream_ref,
            fast_forward,
            remote_append,
            operation_recovery,
            prepared_recovery,
            overwritten_tip,
            clears_operation: operation.is_some(),
        })
    }

    fn already_published(
        &self,
        publication: &Publication,
        publish_mode: PublishMode,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "publish".into(),
                reads: vec![publication.head.clone(), publication.remote_sha.clone()],
                writes: Vec::new(),
                hooks: Vec::new(),
                ref_updates: Vec::new(),
                paths: Vec::new(),
                requires_confirmation: false,
            }));
        }
        if publication.clears_operation {
            self.complete_published_operation()?;
        }
        Ok(CommandResult::Publish(PublishResult {
            branch: self
                .manifest()
                .map_or_default(|manifest| manifest.downstream.branch.clone()),
            head: publication.head.clone(),
            already_published: true,
            fast_forward: true,
            mode: publish_mode,
            recovery_tags: Vec::new(),
            pushed_refs: Vec::new(),
            expected_lease: publication.remote_sha.clone(),
            proposal_branch: None,
            proposal_url: None,
        }))
    }

    fn operation_recovery_is_published(&self, publication: &Publication) -> Result<bool> {
        if let Some(recovery) = &publication.operation_recovery
            && !self.recovery_ref_is_published(&recovery.tag, &recovery.tag_object)?
        {
            return Ok(false);
        }
        if publication.overwritten_tip.is_none() {
            return Ok(true);
        }
        let Some(recovery) = &publication.prepared_recovery else {
            return Ok(false);
        };
        self.recovery_ref_is_published(&recovery.tag, &recovery.tag_object)
    }

    fn recovery_ref_is_published(&self, tag: &str, tag_object: &str) -> Result<bool> {
        let manifest = self.manifest()?;
        let git_ref = format!("refs/tags/{tag}");
        let line = capture(
            &self.repo,
            "git",
            ["ls-remote", &manifest.downstream.remote, &git_ref],
        )?;
        if line.is_empty() {
            return Ok(false);
        }
        let mut fields = line.split_whitespace();
        let actual = fields
            .next()
            .ok_or_else(|| AppError::internal_message("remote ref output has no SHA"))?;
        if fields.next() != Some(git_ref.as_str()) {
            return Err(AppError::internal_message(format!(
                "unexpected remote ref output: {line}"
            )));
        }
        if actual != tag_object {
            return Err(DomainError::publication_ref_mismatch(
                manifest.downstream.remote.clone(),
                git_ref,
                tag_object.to_owned(),
                actual.to_owned(),
            )
            .into());
        }
        Ok(true)
    }

    fn publication_recovery_tags(
        &self,
        publication: &Publication,
    ) -> Result<Vec<(String, String)>> {
        let mut tags = Vec::new();
        if let Some(recovery) = &publication.operation_recovery {
            tags.push((recovery.tag.clone(), recovery.tag_object.clone()));
        }
        if let Some(tip) = &publication.overwritten_tip {
            let recovery = if let Some(recovery) = &publication.prepared_recovery {
                recovery.clone()
            } else {
                let id = recovery_id(tip)?;
                let (tag, tag_object) = self.create_recovery_tag(&id, tip, "publication")?;
                let recovery = RecoveryEvidence {
                    tag,
                    tag_object,
                    old_base: tip.clone(),
                    old_tip: tip.clone(),
                };
                if publication.clears_operation {
                    let mut operation = self.read_operation()?.ok_or_else(|| {
                        DomainError::operation_conflict(
                            "publication operation disappeared before recovery evidence was recorded",
                            None,
                        )
                    })?;
                    operation.publication_recovery = Some(recovery.clone());
                    self.write_operation(&operation)?;
                }
                recovery
            };
            tags.push((recovery.tag, recovery.tag_object));
        }
        for (tag, object) in &tags {
            let _ = self.recovery_ref_is_published(tag, object)?;
        }
        Ok(tags)
    }

    fn execute_publication(
        &self,
        publication: &Publication,
        publish_mode: PublishMode,
    ) -> Result<CommandResult> {
        let manifest = self.manifest()?;
        let recovery_tags = self.publication_recovery_tags(publication)?;
        let actual_remote = self.downstream_sha()?;
        if actual_remote != publication.remote_sha {
            return Err(DomainError::remote_advanced(
                manifest.downstream.remote.clone(),
                publication.downstream_ref.clone(),
                publication.remote_sha.clone(),
                actual_remote,
            )
            .into());
        }

        let mut push = vec![
            "push".to_owned(),
            "--atomic".to_owned(),
            "--progress".to_owned(),
            publication.lease.clone(),
            manifest.downstream.remote.clone(),
        ];
        let mut pushed_refs = Vec::new();
        for (tag, _) in &recovery_tags {
            let tag_ref = format!("refs/tags/{tag}");
            push.push(format!("{tag_ref}:{tag_ref}"));
            pushed_refs.push(tag_ref);
        }
        push.push(publication.branch_refspec.clone());
        pushed_refs.push(publication.branch_refspec.clone());

        if let Err(error) = run_operator(&self.repo, "git", push) {
            return match error {
                AppError::Domain { error, causes: _ } => {
                    Err(DomainError::publication_rejected(&error).into())
                }
                AppError::Internal(_) => Err(error),
            };
        }

        if self.downstream_sha()? != publication.head {
            return Err(AppError::internal_message(
                "published branch differs from HEAD",
            ));
        }
        for (tag, object) in &recovery_tags {
            let tag_ref = format!("refs/tags/{tag}");
            if self.remote_ref_sha(&manifest.downstream.remote, &tag_ref)? != *object {
                return Err(AppError::internal_message(format!(
                    "published recovery tag {tag} differs"
                )));
            }
        }
        if publication.clears_operation {
            self.complete_published_operation()?;
        }
        Ok(CommandResult::Publish(PublishResult {
            branch: manifest.downstream.branch.clone(),
            head: publication.head.clone(),
            already_published: false,
            fast_forward: publication.fast_forward,
            mode: publish_mode,
            recovery_tags: recovery_tags
                .into_iter()
                .map(|(tag, object)| format!("{tag} -> {object}"))
                .collect(),
            pushed_refs,
            expected_lease: publication.remote_sha.clone(),
            proposal_branch: None,
            proposal_url: None,
        }))
    }
}

fn publication_plan(publication: &Publication) -> MutationPlan {
    let mut ref_updates = vec![
        publication.branch_refspec.clone(),
        publication.lease.clone(),
    ];
    if let Some(recovery) = &publication.operation_recovery {
        ref_updates.push(format!("refs/tags/{}", recovery.tag));
    }
    if let Some(recovery) = &publication.prepared_recovery {
        ref_updates.push(format!("refs/tags/{}", recovery.tag));
    } else if let Some(tip) = &publication.overwritten_tip {
        ref_updates.push(format!("new annotated recovery tag at overwritten {tip}"));
    }
    MutationPlan {
        command: "publish".into(),
        reads: vec![publication.head.clone(), publication.remote_sha.clone()],
        writes: Vec::new(),
        hooks: vec!["pre-push via git push".into()],
        ref_updates,
        paths: Vec::new(),
        requires_confirmation: false,
    }
}
