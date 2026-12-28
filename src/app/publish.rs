use ctl_core::git::{Lease, RemoteRepo, gix::ObjectId};

use super::{
    App,
    check::ActivePatchRule,
    github::{self, GitHubOptions, ProposalPrSpec, SmartHttpPush},
    operation::ensure_operation_eq,
    recovery_id,
};
use crate::{
    error::{AppError, AppResult as Result, DomainError, InternalResultExt as _},
    manifest::{PublishMode, RecoveryEvidence},
    manifest_edit::ManifestEdit,
    process::{capture, run, run_operator, succeeds},
    proposal,
    protocol::{CommandResult, ExecutionMode, MutationPlan, PublishArgs, PublishResult},
    state::OperationState,
};

const READY_TO_PUBLISH: &str = "ready_to_publish";

struct Publication {
    result: PublishResult,
    downstream_ref: String,
    lease: String,
    branch_refspec: String,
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
            self.publish_promote(args, mode)
        } else {
            match args.mode.unwrap_or(self.manifest()?.downstream.publish) {
                PublishMode::Rewrite => self.publish_rewrite(mode),
                PublishMode::Append => self.publish_append(mode),
                PublishMode::Propose => self.publish_propose(args, mode),
            }
        }
    }

    fn persist_publish_mode(&mut self, publish: PublishMode, mode: ExecutionMode) -> Result<()> {
        self.require_clean()?;
        self.require_declared_branch()?;
        self.require_no_active_patch()?;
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
                ..MutationPlan::default()
            }));
        }
        let head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        Ok(CommandResult::Publish(PublishResult {
            branch: self.manifest()?.downstream.branch.clone(),
            head,
            already_published: true,
            fast_forward: true,
            mode: publish,
            ..PublishResult::default()
        }))
    }

    fn is_already_published(&self, publication: &Publication) -> Result<bool> {
        Ok(publication.result.expected_lease == publication.result.head
            && (!publication.clears_operation
                || self.operation_recovery_is_published(publication)?))
    }

    fn publish_rewrite(&self, mode: ExecutionMode) -> Result<CommandResult> {
        let publication = self.preflight_publication(PublishMode::Rewrite)?;
        if self.is_already_published(&publication)? {
            self.already_published(&publication, mode)
        } else {
            match mode {
                ExecutionMode::Plan => Ok(CommandResult::Plan(publication_plan(&publication))),
                ExecutionMode::Execute => self.execute_publication(&publication),
            }
        }
    }

    fn publish_append(&self, mode: ExecutionMode) -> Result<CommandResult> {
        if mode == ExecutionMode::Execute {
            self.normalize_append_bridge_head()?;
        }
        let mut publication = self.preflight_publication(PublishMode::Append)?;
        let remote_has_append = publication.remote_append;
        let append_bridge = !publication.result.fast_forward;
        if append_bridge {
            publication.prepared_recovery = None;
            publication.overwritten_tip = None;
        }
        if remote_has_append {
            publication
                .result
                .head
                .clone_from(&publication.result.expected_lease);
            publication.branch_refspec = format!(
                "{}:{}",
                publication.result.expected_lease, publication.downstream_ref
            );
            publication.result.fast_forward = true;
        }
        if self.is_already_published(&publication)? {
            return self.already_published(&publication, mode);
        }
        match mode {
            ExecutionMode::Plan => Ok(CommandResult::Plan(publication_plan(&publication))),
            ExecutionMode::Execute if remote_has_append || !append_bridge => {
                self.execute_publication(&publication)
            }
            ExecutionMode::Execute => self.execute_append_bridge(&mut publication),
        }
    }

    fn execute_append_bridge(&self, publication: &mut Publication) -> Result<CommandResult> {
        let stack_tip = publication.result.head.clone();
        let short = publication
            .result
            .expected_lease
            .get(..12)
            .unwrap_or(&publication.result.expected_lease);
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
                &publication.result.expected_lease,
            ],
        )?;
        publication.result.head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        publication.branch_refspec = format!("HEAD:{}", publication.downstream_ref);
        publication.result.fast_forward = true;
        let result = self.execute_publication(publication);
        let restored = run(&self.repo, "git", ["reset", "--soft", &stack_tip]);
        match (result, restored) {
            (Ok(result), Ok(())) => Ok(result),
            (Ok(_), Err(restoration_error)) => Err(restoration_error),
            (Err(publication_error), Ok(())) => Err(publication_error),
            (Err(AppError::Domain(publication_error)), Err(restoration_error)) => Err(
                DomainError::publication_restoration_failed(&publication_error, &restoration_error)
                    .into(),
            ),
            (Err(publication_error @ AppError::Internal(_)), Err(restoration_error)) => {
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
        if publication.result.expected_lease == publication.result.head {
            return self.already_published(&publication, mode);
        }
        let proposal_branch = self.proposal_branch()?;
        match mode {
            ExecutionMode::Plan => Ok(CommandResult::Plan(MutationPlan {
                command: "publish".into(),
                reads: vec![publication.result.head, publication.result.expected_lease],
                ref_updates: vec![format!("HEAD^{{tree}} -> refs/heads/{proposal_branch}")],
                ..MutationPlan::default()
            })),
            ExecutionMode::Execute => self.execute_propose(publication, args, proposal_branch),
        }
    }

    fn execute_propose(
        &self,
        publication: Publication,
        args: &PublishArgs,
        proposal_branch: String,
    ) -> Result<CommandResult> {
        let remote = self.manifest()?.downstream.remote.clone();
        let branch = publication.result.branch.clone();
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
                &publication.result.expected_lease,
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
        // proposal, so a rejected push never leaves an unreviewed commit where
        // `--promote` looks first. Every step after the accepted push reports
        // that the branch was pushed.
        let after_push = || -> Result<String> {
            run(&self.repo, "git", ["update-ref", &local_ref, &review])?;
            let text = proposal::render(
                self.manifest()?,
                &publication.result.head,
                &publication.result.expected_lease,
            )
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
            AppError::Domain(error) => error.after_proposal_push(&proposal_branch).into(),
            AppError::Internal(_) => {
                error.context(format!("proposal branch {proposal_branch} was pushed"))
            }
        })?;
        let mut result = publication.result;
        result.head = review;
        result.fast_forward = false;
        result.pushed_refs = vec![pushed_ref];
        result.proposal_branch = Some(proposal_branch);
        result.proposal_url = Some(proposal_url);
        Ok(CommandResult::Publish(result))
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
        if parent == publication.result.expected_lease {
            self.publish_rewrite(mode)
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

    fn verify_publishable_operation(&self, operation: &OperationState, head: &str) -> Result<()> {
        ensure_operation_eq(
            operation,
            operation.phase.as_str(),
            READY_TO_PUBLISH,
            || {
                format!(
                    "operation {} is in phase {} and is not ready to publish",
                    operation.id, operation.phase
                )
            },
        )?;
        if operation.new_tip.as_deref() != Some(head) {
            return Err(AppError::internal_message(
                "operation does not describe current HEAD",
            ));
        }
        self.check_operation(operation)
    }

    fn preflight_publication(&self, publish_mode: PublishMode) -> Result<Publication> {
        self.require_clean()?;
        self.require_declared_branch()?;
        self.require_no_active_patch()?;
        self.check_repository(ActivePatchRule::Forbid)?;

        let head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        let operation = self.read_operation()?;
        if let Some(operation) = &operation {
            self.verify_publishable_operation(operation, &head)?;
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
        let remote_append = publish_mode == PublishMode::Append
            && succeeds(
                &self.repo,
                "git",
                ["cat-file", "-e", &format!("{remote_sha}^{{commit}}")],
            )?
            && match (self.append_bridge_parents(&remote_sha)?, &expected_remote) {
                (Some((stack_tip, previous_tip)), Some(expected)) => {
                    stack_tip == head
                        && (previous_tip == *expected
                            || (operation.is_none() && remote_sha == *expected))
                }
                _ => false,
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
            Err(AppError::internal_message(
                "publication recovery does not preserve the expected remote tip",
            ))
        } else {
            Ok(Publication {
                result: PublishResult {
                    branch: self.manifest()?.downstream.branch.clone(),
                    head,
                    fast_forward,
                    mode: publish_mode,
                    expected_lease: remote_sha.clone(),
                    ..PublishResult::default()
                },
                lease: format!("--force-with-lease={downstream_ref}:{remote_sha}"),
                branch_refspec: format!("HEAD:{downstream_ref}"),
                downstream_ref,
                remote_append,
                operation_recovery,
                prepared_recovery,
                overwritten_tip,
                clears_operation: operation.is_some(),
            })
        }
    }

    fn already_published(
        &self,
        publication: &Publication,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "publish".into(),
                reads: vec![
                    publication.result.head.clone(),
                    publication.result.expected_lease.clone(),
                ],
                ..MutationPlan::default()
            }));
        }
        if publication.clears_operation {
            self.complete_published_operation()?;
        }
        let mut result = publication.result.clone();
        result.already_published = true;
        result.fast_forward = true;
        Ok(CommandResult::Publish(result))
    }

    fn operation_recovery_is_published(&self, publication: &Publication) -> Result<bool> {
        let operation_ok = match &publication.operation_recovery {
            Some(recovery) => {
                self.recovery_ref_is_published(&recovery.tag, &recovery.tag_object)?
            }
            None => true,
        };
        if !operation_ok {
            return Ok(false);
        }
        match (&publication.overwritten_tip, &publication.prepared_recovery) {
            (None, None | Some(_)) => Ok(true),
            (Some(_), None) => Ok(false),
            (Some(_), Some(recovery)) => {
                self.recovery_ref_is_published(&recovery.tag, &recovery.tag_object)
            }
        }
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
        match (
            fields.next() == Some(git_ref.as_str()),
            actual == tag_object,
        ) {
            (false, _) => Err(AppError::internal_message(format!(
                "unexpected remote ref output: {line}"
            ))),
            (true, false) => Err(DomainError::publication_ref_mismatch(
                manifest.downstream.remote.clone(),
                git_ref,
                tag_object.to_owned(),
                actual.to_owned(),
            )
            .into()),
            (true, true) => Ok(true),
        }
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

    fn execute_publication(&self, publication: &Publication) -> Result<CommandResult> {
        let manifest = self.manifest()?;
        let recovery_tags = self.publication_recovery_tags(publication)?;
        let actual_remote = self.downstream_sha()?;
        if actual_remote != publication.result.expected_lease {
            return Err(DomainError::remote_advanced(
                manifest.downstream.remote.clone(),
                publication.downstream_ref.clone(),
                publication.result.expected_lease.clone(),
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

        run_operator(&self.repo, "git", push).map_err(|error| match error {
            AppError::Domain(error) => DomainError::publication_rejected(&error).into(),
            AppError::Internal(_) => error,
        })?;

        self.verify_published_refs(
            &manifest.downstream.remote,
            &publication.result.head,
            &recovery_tags,
        )?;
        if publication.clears_operation {
            self.complete_published_operation()?;
        }
        let mut result = publication.result.clone();
        result.recovery_tags = recovery_tags
            .into_iter()
            .map(|(tag, object)| format!("{tag} -> {object}"))
            .collect();
        result.pushed_refs = pushed_refs;
        Ok(CommandResult::Publish(result))
    }

    fn verify_published_refs(
        &self,
        remote: &str,
        head: &str,
        recovery_tags: &[(String, String)],
    ) -> Result<()> {
        if self.downstream_sha()? != head {
            return Err(AppError::internal_message(
                "published branch differs from HEAD",
            ));
        }
        for (tag, object) in recovery_tags {
            let tag_ref = format!("refs/tags/{tag}");
            if self.remote_ref_sha(remote, &tag_ref)? != *object {
                return Err(AppError::internal_message(format!(
                    "published recovery tag {tag} differs"
                )));
            }
        }
        Ok(())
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
        reads: vec![
            publication.result.head.clone(),
            publication.result.expected_lease.clone(),
        ],
        hooks: vec!["pre-push via git push".into()],
        ref_updates,
        ..MutationPlan::default()
    }
}
