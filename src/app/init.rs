use std::ffi::OsString;
use std::iter;
use std::path::Path;

use ctl_core::git::Lease;

use super::check::ActivePatchRule;
use super::github::{self, GitHubOptions, SmartHttpPush};
use super::{App, FetchOutput, fetch_upstream, resolve_target, upstream_tracking_ref};
use crate::error::{AppError, AppResult as Result, DomainError, InternalResultExt as _};
use crate::manifest;
use crate::manifest::{
    Base, BaseTarget, Contracts, Documents, Downstream, Manifest, Patch, PatchLayer, SCHEMA,
    TargetForm, Upstream,
};
use crate::process::{capture, run, run_operator};
use crate::protocol::{CommandResult, ExecutionMode, InitArgs, InitResult, MutationPlan};

impl App {
    pub(crate) fn init(&mut self, args: InitArgs, mode: ExecutionMode) -> Result<CommandResult> {
        if self.manifest_present() {
            if args.is_bootstrap() {
                return Err(DomainError::invalid_request(
                    "bootstrap options require an absent manifest",
                )
                .into());
            }
            self.manifest()?;
            return self.hydrate(mode);
        }
        self.bootstrap(args, mode)
    }

    fn bootstrap(&mut self, args: InitArgs, mode: ExecutionMode) -> Result<CommandResult> {
        let upstream_remote = required(args.upstream_remote, "--upstream-remote")?;
        let upstream_url = required(args.upstream_url, "--upstream-url")?;
        let upstream_ref = required(args.upstream_ref, "--upstream-ref")?;
        let downstream_remote = required(args.downstream_remote, "--downstream-remote")?;
        let downstream_branch = required(args.downstream_branch, "--downstream-branch")?;
        let base = required(args.base, "--base")?;
        let ledger = required(args.ledger, "--ledger")?;
        let exports = required(args.exports, "--exports")?;
        let bookkeeping_patch = required(args.bookkeeping_patch, "--bookkeeping-patch")?;
        let manifest_relative = self
            .manifest_path
            .strip_prefix(&self.repo)
            .internal(format!(
                "make {} relative to {}",
                self.manifest_path.display(),
                self.repo.display()
            ))?
            .to_string_lossy()
            .into_owned();
        let mut scope = vec![
            manifest_relative.clone(),
            ledger.clone(),
            format!("{}/**", exports.trim_end_matches('/')),
        ];
        for path in args.bookkeeping_scope {
            if !scope.contains(&path) {
                scope.push(path);
            }
        }
        // Untracked files inside the bookkeeping scope, such as the mise
        // configuration that mounts the fork task, join the bookkeeping
        // patch. Every other change still refuses.
        let inventory = self.worktree_inventory()?;
        let exports_prefix = format!("{}/", exports.trim_end_matches('/'));
        let (captured, untracked_outside): (Vec<String>, Vec<String>) =
            inventory.untracked.into_iter().partition(|path| {
                // Bootstrap writes the manifest, the ledger, and the exports
                // itself, so an existing untracked file at any
                // of those paths is not captured: it would be
                // overwritten, or fail the export check after mutation.
                *path != manifest_relative
                    && *path != ledger
                    && !path.starts_with(&exports_prefix)
                    && scope
                        .iter()
                        .any(|pattern| manifest::scope_matches(pattern, path))
            });
        let mut blocking = inventory.staged;
        blocking.extend(inventory.unstaged);
        blocking.extend(untracked_outside);
        if !blocking.is_empty() {
            blocking.sort();
            blocking.dedup();
            return Err(DomainError::dirty_worktree(blocking).into());
        }
        if self.current_branch()? != downstream_branch {
            return Err(DomainError::invalid_request(format!(
                "current branch must equal downstream branch {downstream_branch}"
            ))
            .into());
        }
        if !self.stg_series()?.is_empty() {
            return Err(DomainError::invalid_request(
                "bootstrap requires no existing StGit patches",
            )
            .into());
        }

        ensure_remote(&self.repo, &upstream_remote, &upstream_url)?;
        run(
            &self.repo,
            "git",
            ["remote", "set-url", "--push", &upstream_remote, "DISABLED"],
        )?;
        let target = resolve_target(&self.repo, &upstream_remote, &base)?;
        let head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        if head != target.commit {
            return Err(DomainError::invalid_request(format!(
                "bootstrap HEAD is {head}, expected base {}",
                target.commit
            ))
            .into());
        }
        let downstream_ref = format!("refs/heads/{downstream_branch}");
        let create_downstream = self
            .remote_ref_sha_if_present(&downstream_remote, &downstream_ref)?
            .is_none();
        let patch = Patch {
            name: bookkeeping_patch.clone(),
            layer: PatchLayer::Tooling,
            purpose: "Own fork policy, generated evidence, and integration configuration.".into(),
            upstream_status: "inappropriate: downstream-only fork maintenance".into(),
            drop_when: "The downstream fork is retired.".into(),
            trailers: Vec::new(),
            checks: Vec::new(),
            scope,
        };
        let mut manifest = Manifest {
            schema: SCHEMA,
            downstream: Downstream {
                remote: downstream_remote,
                branch: downstream_branch,
                recovery_tag_prefix: "forkctl/recovery".into(),
                publish: args.publish.unwrap_or_default(),
            },
            upstream: Upstream {
                remote: upstream_remote,
                url: upstream_url,
                fetch_ref: upstream_ref,
            },
            base: Base {
                target: target.clone(),
                canonical: target.commit.clone(),
                stack: target.commit.clone(),
            },
            documents: Documents { ledger, exports },
            bookkeeping_patch: bookkeeping_patch.clone(),
            patches: vec![patch.clone()],
            disabled_patches: Vec::new(),
            history: Vec::new(),
            contracts: Contracts {
                allow_base: args.allow_base,
                required_text: args.required_text,
            },
        };
        manifest
            .validate(&self.repo, &self.manifest_path)
            .internal("validate bootstrapped manifest")?;
        // A release tag may sit off the upstream branch. Canonical is where the
        // base meets that branch, as rebase records it, and the tag's
        // own commits are drift that allow_base must cover. Both are
        // settled before anything is pushed or written.
        fetch_upstream(&self.repo, &manifest.upstream, FetchOutput::Quiet)?;
        let upstream_tracking = upstream_tracking_ref(&manifest.upstream)?;
        manifest.base.canonical = match capture(
            &self.repo,
            "git",
            ["merge-base", &target.commit, &upstream_tracking],
        ) {
            Ok(canonical) => canonical,
            // git merge-base exits non-zero when the two commits share no
            // history.
            Err(AppError::Domain {
                error: _,
                causes: _,
            }) => {
                return Err(DomainError::invalid_request(format!(
                    "base {} shares no history with {upstream_tracking}",
                    target.commit
                ))
                .into());
            }
            Err(error) => return Err(error),
        };
        self.check_allowed_diff(
            &manifest.base.canonical,
            &target.commit,
            &manifest.contracts.allow_base,
            "pre-stack drift",
        )?;
        let downstream_tracking = format!(
            "{}/{}",
            manifest.downstream.remote, manifest.downstream.branch
        );
        let mut writes = vec![
            manifest_relative,
            manifest.documents.ledger.clone(),
            bookkeeping_patch.clone(),
            format!(
                "branch.{}.merge tracking {downstream_tracking}",
                manifest.downstream.branch
            ),
        ];
        writes.extend(captured.iter().cloned());
        let downstream_url = capture(
            &self.repo,
            "git",
            [
                "config",
                "--get",
                &format!("remote.{}.url", manifest.downstream.remote),
            ],
        )
        .ok();
        let github_options = GitHubOptions {
            token_cmd: args.github_token_cmd.as_deref(),
            host: args.github_host.as_deref(),
        };
        let github_target = downstream_url
            .as_deref()
            .and_then(|url| github::parse_allowed_remote(url, github_options.host));
        let mut hooks = vec!["commit-msg and pre-commit via StGit".to_owned()];
        let mut ref_updates = Vec::new();
        if create_downstream {
            if github_target.is_none() {
                hooks.push("git push creating the downstream branch".into());
            }
            ref_updates.push(format!(
                "{} -> {} {downstream_ref} (create)",
                target.commit, manifest.downstream.remote
            ));
        }
        let plan = MutationPlan {
            command: "init".into(),
            reads: vec![head, target.selector.clone()],
            writes,
            hooks,
            ref_updates,
            paths: patch.scope.clone(),
            requires_confirmation: false,
        };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(plan));
        }
        let tracking_ref = format!("refs/remotes/{downstream_tracking}");
        if let Some(gh_repo) = github_target {
            let needs_github = create_downstream || !args.no_set_default_branch;
            if needs_github {
                let client = github::build_client(&gh_repo, github_options)?;
                let runner = github::blocking_runner()?;
                if create_downstream {
                    github::create_branch_on_github(
                        &runner,
                        &client,
                        SmartHttpPush {
                            repo_dir: &self.repo,
                            remote_name: &manifest.downstream.remote,
                            target: &gh_repo,
                            ref_name: &downstream_ref,
                            new_oid_hex: &target.commit,
                            lease: Lease::ExpectAbsent,
                            options: github_options,
                        },
                    )?;
                }
                if !args.no_set_default_branch {
                    github::ensure_default_branch(
                        &runner,
                        &client,
                        &gh_repo,
                        &manifest.downstream.branch,
                    )?;
                }
            }
            if create_downstream {
                run(
                    &self.repo,
                    "git",
                    ["update-ref", &tracking_ref, &target.commit],
                )?;
            } else {
                run(
                    &self.repo,
                    "git",
                    [
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        &manifest.downstream.remote,
                        &format!("+{downstream_ref}:{tracking_ref}"),
                    ],
                )?;
            }
        } else {
            // The downstream branch starts at the exact base, so the first
            // publish is a plain fast-forward. The empty lease requires that
            // the branch still does not exist.
            if create_downstream {
                run_operator(
                    &self.repo,
                    "git",
                    [
                        "push",
                        "--progress",
                        &format!("--force-with-lease={downstream_ref}:"),
                        &manifest.downstream.remote,
                        &format!("{}:{downstream_ref}", target.commit),
                    ],
                )?;
            }
            run(
                &self.repo,
                "git",
                [
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    &manifest.downstream.remote,
                    &format!("+{downstream_ref}:{tracking_ref}"),
                ],
            )?;
        }
        run(
            &self.repo,
            "git",
            [
                "branch",
                &format!("--set-upstream-to={downstream_tracking}"),
                &manifest.downstream.branch,
            ],
        )?;
        self.write_new_manifest(manifest)?;
        let ledger_path = self.write_ledger()?;
        run(&self.repo, "stg", ["init"])?;
        run(
            &self.repo,
            "stg",
            ["new", "--message", &patch.message(), &bookkeeping_patch],
        )?;
        let mut add = vec![OsString::from("add"), OsString::from("--")];
        add.push(self.manifest_path.as_os_str().to_owned());
        add.push(ledger_path.as_os_str().to_owned());
        add.extend(captured.iter().map(OsString::from));
        run(&self.repo, "git", add)?;
        run(&self.repo, "stg", ["refresh", "--index"])?;
        let check = self.check_repository(ActivePatchRule::Forbid)?;
        Ok(CommandResult::Init(InitResult {
            created: true,
            hydrated: false,
            manifest: self.manifest_path.display().to_string(),
            base_target: target,
            bookkeeping_commit: self.patch_commit(&bookkeeping_patch)?,
            check,
        }))
    }

    fn fetch_target(&self, target: &BaseTarget, output: FetchOutput) -> Result<()> {
        let manifest = self.manifest()?;
        let selector = if target.form == TargetForm::Tag && target.tag_object.is_some() {
            target.selector.as_str()
        } else {
            target.commit.as_str()
        };
        let mut args = vec!["fetch"];
        if output == FetchOutput::Quiet {
            args.push("--quiet");
        }
        args.extend(["--no-tags", manifest.upstream.remote.as_str(), selector]);
        run(&self.repo, "git", args)?;
        let resolved = capture(&self.repo, "git", ["rev-parse", "FETCH_HEAD^{commit}"])?;
        if resolved != target.commit {
            return Err(AppError::internal_message(format!(
                "recorded target {} resolves to {resolved}, expected {}",
                target.selector, target.commit
            )));
        }
        self.verify_target_evidence(target)
    }

    fn hydrate(&self, mode: ExecutionMode) -> Result<CommandResult> {
        self.require_clean()?;
        self.require_declared_branch()?;
        self.require_no_operation()?;
        let manifest = self.manifest()?.clone();
        let plan = MutationPlan {
            command: "init".into(),
            reads: vec![self.manifest_path.display().to_string()],
            writes: vec!["StGit metadata when absent".into()],
            hooks: Vec::new(),
            ref_updates: manifest
                .recovery_evidence()
                .into_iter()
                .map(|recovery| format!("refs/tags/{}", recovery.tag))
                .collect(),
            paths: Vec::new(),
            requires_confirmation: false,
        };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(plan));
        }
        ensure_remote(
            &self.repo,
            &manifest.upstream.remote,
            &manifest.upstream.url,
        )?;
        run(
            &self.repo,
            "git",
            [
                "remote",
                "set-url",
                "--push",
                &manifest.upstream.remote,
                "DISABLED",
            ],
        )?;
        self.fetch_upstream(FetchOutput::Quiet)?;
        self.fetch_target(&manifest.base.target, FetchOutput::Quiet)?;
        for recovery in manifest.recovery_evidence() {
            if self
                .local_tag_object(&recovery.tag)
                .is_some_and(|object| object == recovery.tag_object)
            {
                continue;
            }
            let tag_ref = format!("refs/tags/{}", recovery.tag);
            let refspec = format!("+{tag_ref}:{tag_ref}");
            run(
                &self.repo,
                "git",
                [
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    &manifest.downstream.remote,
                    &refspec,
                ],
            )
            .map_err(|error| {
                DomainError::check_failed(format!(
                    "history recovery tag {} is unavailable from {}: {error}; restore the published recovery tag before hydrating this clone",
                    recovery.tag, manifest.downstream.remote
                ))
            })?;
        }
        let actual = self.stg_series()?;
        let expected = manifest.patch_names();
        let hydrated = if actual == expected {
            false
        } else {
            if !actual.is_empty() {
                return Err(DomainError::invalid_request(format!(
                    "existing StGit stack differs: {}",
                    actual.join(", ")
                ))
                .into());
            }
            let head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
            if let Some(stack_tip) = self.append_bridge_stack_tip(&head)? {
                run(&self.repo, "git", ["reset", "--hard", &stack_tip])?;
            }
            run(&self.repo, "stg", ["init"])?;
            let command = iter::once("uncommit".to_owned())
                .chain(expected.iter().rev().cloned())
                .collect::<Vec<_>>();
            run(&self.repo, "stg", command)?;
            true
        };
        let check = self.check_repository(ActivePatchRule::Forbid)?;
        Ok(CommandResult::Init(InitResult {
            created: false,
            hydrated,
            manifest: self.manifest_path.display().to_string(),
            base_target: manifest.base.target,
            bookkeeping_commit: self.patch_commit(&manifest.bookkeeping_patch)?,
            check,
        }))
    }
}

fn ensure_remote(repo: &Path, name: &str, url: &str) -> Result<()> {
    match capture(repo, "git", ["remote", "get-url", name]) {
        Ok(actual) => {
            if actual != url {
                return Err(DomainError::invalid_request(format!(
                    "remote {name} is {actual}, expected {url}"
                ))
                .into());
            }
            Ok(())
        }
        Err(_) => run(repo, "git", ["remote", "add", name, url]),
    }
}

fn required<T>(value: Option<T>, option: &str) -> Result<T> {
    value.ok_or_else(|| DomainError::invalid_request(format!("{option} is required")).into())
}
