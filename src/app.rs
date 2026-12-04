mod check;
mod contract;
mod declared;
mod init;
mod operation;
mod patch;
mod publish;
mod rebase;
mod status;
mod upgrade;

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs, iter};

use ctl_core::input;
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;

use crate::error::{AppError, AppResult as Result, DomainError, InternalResultExt as _};
use crate::manifest::{
    BaseTarget, Manifest, Patch, RecoveryEvidence, SCHEMA, TargetType, Upstream,
};
use crate::manifest_codec::ManifestFormat;
use crate::manifest_edit::{ManifestEdit, edit_yaml};
use crate::manifest_upgrade::EARLIER_SCHEMA;
use crate::process::{capture, output, output_with_config, run, succeeds};
use crate::protocol::CheckResult;
use crate::state::{ActivePatchState, JournalCommand, OperationState, PatchCommitEvidence};
use crate::{ledger, manifest, manifest_upgrade};

const EXPORT_TEMPLATE: &str = include_str!("patchexport.tmpl");
const APPEND_BRIDGE_MESSAGE_PREFIX: &str = "forkctl: keep published history ";

pub(crate) struct App {
    pub(super) repo: PathBuf,
    pub(super) manifest_path: PathBuf,
    pub(super) manifest_format: ManifestFormat,
    pub(super) manifest: Option<Manifest>,
    pub(super) manifest_error: Option<String>,
    /// The tracked manifest text the edits below apply to.
    pub(super) manifest_text: Option<String>,
    /// Changes applied to `manifest` and not yet written.
    pub(super) manifest_edits: Vec<ManifestEdit>,
    /// Each input limit the repository raises above the library default.
    pub(crate) input_warnings: Vec<String>,
}

impl App {
    pub(crate) fn discover(manifest_arg: &Path) -> Result<Self> {
        let cwd = env::current_dir().internal("read current directory")?;
        let repo = capture(&cwd, "git", ["rev-parse", "--show-toplevel"])
            .map(PathBuf::from)
            .map_err(|error| DomainError::repository_not_found(error.to_string()))?;
        // Later patches may own mise.toml / the manifest. An in-flight
        // refresh pops them. Restore the last snapshot so `mise run fork`
        // and operation continue/abort stay usable.
        restore_workspace_bootstrap(&repo);
        // A malformed .config/input.<ext> blocks a YAML manifest like an
        // unreadable one, so operation status, continue, and abort still run
        // from the snapshot.
        let (input_warnings, input_error) = match input::use_repo_limits(&repo) {
            Ok(loosened) => (loosened.iter().map(ToString::to_string).collect(), None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        let manifest_path = if manifest_arg.is_absolute() {
            manifest_arg.to_owned()
        } else {
            repo.join(manifest_arg)
        };
        let manifest_format = ManifestFormat::from_path(&manifest_path)?;
        let (manifest, manifest_error, manifest_text) = match fs::read(&manifest_path) {
            // The limits govern only YAML parsing, and an absent manifest is
            // not blocked.
            Ok(_) if manifest_format == ManifestFormat::Yaml && input_error.is_some() => {
                (None, input_error, None)
            }
            Ok(bytes) => {
                let parsed = manifest_format.parse(&bytes, &manifest_path);
                let text = String::from_utf8(bytes).ok();
                match parsed {
                    Ok(manifest) => match manifest.validate(&repo, &manifest_path) {
                        Ok(()) => (Some(manifest), None, text),
                        Err(error) => (None, Some(error.to_string()), None),
                    },
                    Err(error) => {
                        let hint = text.as_deref().and_then(|text| {
                            earlier_schema_hint(manifest_format, text, &manifest_path)
                        });
                        (None, Some(hint.unwrap_or_else(|| error.to_string())), None)
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (None, None, None),
            Err(error) => {
                return Err(AppError::internal(
                    error,
                    format!("read {}", manifest_path.display()),
                ));
            }
        };
        Ok(Self {
            repo,
            manifest_path,
            manifest_format,
            manifest,
            manifest_error,
            manifest_text,
            manifest_edits: Vec::new(),
            input_warnings,
        })
    }

    pub(super) fn manifest(&self) -> Result<&Manifest> {
        match (&self.manifest, &self.manifest_error) {
            (Some(manifest), _) => Ok(manifest),
            (None, Some(error)) => Err(DomainError::manifest_invalid(error.clone()).into()),
            (None, None) => Err(DomainError::manifest_invalid(format!(
                "no forkctl manifest at {}",
                self.manifest_path.display()
            ))
            .into()),
        }
    }

    pub(super) fn manifest_present(&self) -> bool {
        self.manifest.is_some() || self.manifest_error.is_some()
    }

    /// Apply `edits` to the typed manifest now; `write_manifest` writes them.
    pub(super) fn edit_manifest(
        &mut self,
        edits: impl IntoIterator<Item = ManifestEdit>,
    ) -> Result<()> {
        if self.manifest.is_none() {
            self.manifest()?;
        }
        let manifest = self
            .manifest
            .as_mut()
            .ok_or_else(|| AppError::internal_message("forkctl manifest is unavailable"))?;
        for edit in edits {
            manifest.apply(&edit);
            self.manifest_edits.push(edit);
        }
        Ok(())
    }

    pub(super) fn require_clean(&self) -> Result<()> {
        let paths = self.dirty_paths()?;
        if paths.is_empty() {
            Ok(())
        } else {
            Err(DomainError::dirty_worktree(paths).into())
        }
    }

    pub(super) fn require_no_active_patch(&self) -> Result<()> {
        match self.read_active()? {
            Some(active) => Err(DomainError::active_patch_exists(active.name().to_string()).into()),
            None => Ok(()),
        }
    }

    pub(super) fn require_active_patch(&self) -> Result<ActivePatchState> {
        self.read_active()?
            .ok_or_else(|| DomainError::active_patch_required().into())
    }

    pub(super) fn require_no_operation(&self) -> Result<()> {
        match self.read_operation()? {
            Some(operation) => Err(DomainError::operation_in_progress(&operation).into()),
            None => Ok(()),
        }
    }

    pub(super) fn require_operation(&self) -> Result<OperationState> {
        self.read_operation()?.ok_or_else(|| {
            DomainError::invalid_request("no forkctl operation is in progress").into()
        })
    }

    pub(super) fn require_declared_branch(&self) -> Result<()> {
        let manifest = self.manifest()?;
        let actual = self.current_branch()?;
        if actual != manifest.downstream.branch {
            return Err(DomainError::invalid_request(format!(
                "current branch is {actual}, expected {}",
                manifest.downstream.branch
            ))
            .into());
        }
        // A branch with no upstream is reported like a wrong one, with the
        // command that fixes it.
        let tracking = capture(
            &self.repo,
            "git",
            [
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )
        .ok();
        let expected = format!(
            "{}/{}",
            manifest.downstream.remote, manifest.downstream.branch
        );
        if tracking.as_deref() != Some(expected.as_str()) {
            return Err(
                DomainError::wrong_tracking(&actual, tracking.as_deref(), &expected).into(),
            );
        }
        Ok(())
    }

    pub(super) fn current_branch(&self) -> Result<String> {
        capture(
            &self.repo,
            "git",
            ["symbolic-ref", "--quiet", "--short", "HEAD"],
        )
        .map_err(|error| AppError::Domain {
            error: Box::new(DomainError::invalid_request(
                "repository is in detached HEAD state",
            )),
            causes: vec![error.to_string()],
        })
    }

    pub(super) fn worktree_inventory(&self) -> Result<WorktreeInventory> {
        // Not `capture`: trimming would eat the leading space of an
        // unstaged-only first entry.
        let status = output(
            &self.repo,
            "git",
            ["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?;
        let status =
            String::from_utf8(status.stdout).internal("decode git status output as UTF-8")?;
        let mut inventory = WorktreeInventory::default();
        let mut fields = status.split('\0').filter(|entry| !entry.is_empty());
        while let Some(entry) = fields.next() {
            if entry.len() < 4 {
                continue;
            }
            let bytes = entry.as_bytes();
            let x = char::from(bytes[0]);
            let y = char::from(bytes[1]);
            let path = entry[3..].to_string();
            // Rename and copy entries carry their original path in the
            // following field. Both sides are affected, so both are
            // inventoried; reading the original as its own
            // entry would strip three characters from a real repository path.
            let origin = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
                fields.next().map(str::to_string)
            } else {
                None
            };
            if x == '?' && y == '?' {
                inventory.untracked.push(path);
            } else {
                if x != ' ' {
                    inventory.staged.push(path.clone());
                    inventory.staged.extend(origin.clone());
                }
                if y != ' ' {
                    inventory.unstaged.push(path);
                    inventory.unstaged.extend(origin);
                }
            }
        }
        for values in [
            &mut inventory.staged,
            &mut inventory.unstaged,
            &mut inventory.untracked,
        ] {
            values.sort();
            values.dedup();
        }
        Ok(inventory)
    }

    pub(super) fn dirty_paths(&self) -> Result<Vec<String>> {
        let inventory = self.worktree_inventory()?;
        let mut paths = inventory.staged;
        paths.extend(inventory.unstaged);
        paths.extend(inventory.untracked);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    pub(super) fn upstream_tracking_ref(&self) -> Result<String> {
        upstream_tracking_ref(&self.manifest()?.upstream)
    }

    pub(super) fn fetch_upstream(&self, quiet: bool) -> Result<()> {
        fetch_upstream(&self.repo, &self.manifest()?.upstream, quiet)
    }

    pub(super) fn fetch_target(&self, target: &BaseTarget, quiet: bool) -> Result<()> {
        let manifest = self.manifest()?;
        let selector = if target.target_type == TargetType::Tag && target.tag_object.is_some() {
            target.selector.as_str()
        } else {
            target.commit.as_str()
        };
        let mut args = vec!["fetch"];
        if quiet {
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

    pub(super) fn resolve_target(&self, selector: &str) -> Result<BaseTarget> {
        let manifest = self.manifest()?;
        resolve_target(&self.repo, &manifest.upstream.remote, selector)
    }

    pub(super) fn verify_target_evidence(&self, target: &BaseTarget) -> Result<()> {
        target
            .validate()
            .internal("validate recorded target evidence")?;
        run(
            &self.repo,
            "git",
            ["cat-file", "-e", &format!("{}^{{commit}}", target.commit)],
        )?;
        if let Some(object) = &target.tag_object {
            if capture(&self.repo, "git", ["cat-file", "-t", object])? != "tag" {
                return Err(AppError::internal_message(
                    "recorded tag_object is not an annotated tag",
                ));
            }
            let peeled = capture(
                &self.repo,
                "git",
                ["rev-parse", &format!("{object}^{{commit}}")],
            )?;
            if peeled != target.commit {
                return Err(AppError::internal_message(format!(
                    "tag object peels to {peeled}, expected {}",
                    target.commit
                )));
            }
        }
        Ok(())
    }

    pub(super) fn patches_above(&self, name: &str) -> Result<Vec<String>> {
        let series = self.stg_series()?;
        let index = series.iter().position(|candidate| candidate == name);
        match index {
            Some(index) => Ok(series[index + 1..].to_vec()),
            None => Ok(Vec::new()),
        }
    }

    pub(super) fn stg_series(&self) -> Result<Vec<String>> {
        Ok(nonempty_lines(&capture(
            &self.repo,
            "stg",
            ["series", "--all", "--no-prefix"],
        )?))
    }

    pub(super) fn patch_commit(&self, patch: &str) -> Result<String> {
        capture(&self.repo, "stg", ["id", patch])
    }

    pub(super) fn patch_paths(&self, commit: &str) -> Result<Vec<String>> {
        Ok(nonempty_lines(&capture(
            &self.repo,
            "git",
            ["diff-tree", "--no-commit-id", "--name-only", "-r", commit],
        )?))
    }

    pub(super) fn export_patch(&self, patch: &Patch) -> Result<Vec<u8>> {
        let directory = tempfile::tempdir().internal("create patch export directory")?;
        let template_path = directory.path().join("patchexport.tmpl");
        fs::write(&template_path, EXPORT_TEMPLATE)
            .internal(format!("write {}", template_path.display()))?;
        // An export is byte-identical in every clone: full blob ids do not
        // depend on how many objects a clone holds, and an empty
        // `stgit.diff-opts` keeps clone and user configuration out of the diff.
        Ok(output_with_config(
            &self.repo,
            "stg",
            [
                OsStr::new("export"),
                OsStr::new("--stdout"),
                OsStr::new("--template"),
                template_path.as_os_str(),
                OsStr::new("--diff-opt"),
                OsStr::new("--full-index"),
                OsStr::new(&patch.name),
            ],
            &[("stgit.diff-opts", "")],
        )?
        .stdout)
    }

    pub(super) fn write_exports(&self) -> Result<Vec<PathBuf>> {
        let manifest = self.manifest()?;
        let mut expected = Vec::new();
        let exports_dir = self.repo.join(&manifest.documents.exports);
        fs::create_dir_all(&exports_dir).internal(format!("create {}", exports_dir.display()))?;
        for export in manifest.source_exports() {
            let path = self.repo.join(&export.path);
            write_atomic(&path, &self.export_patch(export.patch)?)?;
            expected.push(path);
        }
        let expected_set = expected.iter().cloned().collect::<HashSet<_>>();
        for entry in
            fs::read_dir(&exports_dir).internal(format!("read {}", exports_dir.display()))?
        {
            let path = entry
                .internal(format!("read entry in {}", exports_dir.display()))?
                .path();
            if path
                .extension()
                .is_some_and(|extension| extension == "patch")
                && !expected_set.contains(&path)
            {
                fs::remove_file(&path).internal(format!("remove {}", path.display()))?;
                expected.push(path);
            }
        }
        Ok(expected)
    }

    pub(super) fn reconstruct_tree(&self) -> Result<String> {
        let manifest = self.manifest()?;
        let temp = tempfile::tempdir().internal("create verification directory")?;
        let clone = temp.path().join("repo");
        run(
            &self.repo,
            "git",
            [
                OsStr::new("clone"),
                OsStr::new("--shared"),
                OsStr::new("--quiet"),
                OsStr::new("--no-checkout"),
                self.repo.as_os_str(),
                clone.as_os_str(),
            ],
        )?;
        run(
            &clone,
            "git",
            [
                "checkout",
                "--quiet",
                "-b",
                "check-stack",
                &manifest.base.stack,
            ],
        )?;
        run(&clone, "stg", ["init"])?;
        for export in manifest.source_exports() {
            let path = self.repo.join(export.path);
            run(
                &clone,
                "stg",
                [OsStr::new("import"), OsStr::new("--3way"), path.as_os_str()],
            )?;
        }
        capture(&clone, "git", ["rev-parse", "HEAD^{tree}"])
    }

    pub(super) fn expected_reconstructed_tree(&self) -> Result<String> {
        let manifest = self.manifest()?;
        if let Some(export) = manifest.source_exports().last() {
            let commit = self.patch_commit(&export.patch.name)?;
            capture(
                &self.repo,
                "git",
                ["rev-parse", &format!("{commit}^{{tree}}")],
            )
        } else {
            capture(
                &self.repo,
                "git",
                ["rev-parse", &format!("{}^{{tree}}", manifest.base.stack)],
            )
        }
    }

    /// Write the pending edits: in place for YAML, in full for JSON.
    pub(super) fn write_manifest(&mut self) -> Result<()> {
        let manifest = self.manifest()?;
        let text = match self.manifest_format {
            ManifestFormat::Yaml => {
                // Only an operation that an earlier forkctl started lacks its
                // manifest.source snapshot.
                let source = self.manifest_text.as_deref().ok_or_else(|| {
                    DomainError::operation_conflict(
                        format!(
                            "no manifest text to edit for {}: an earlier forkctl started this operation without a manifest.source snapshot; run mise run fork operation abort --yes, then start the command again",
                            self.manifest_path.display()
                        ),
                        None,
                    )
                })?;
                edit_yaml(source, &self.manifest_path, &self.manifest_edits, manifest)?
            }
            ManifestFormat::Json => String::from_utf8(
                self.manifest_format
                    .serialize(manifest)
                    .internal(format!("serialize {}", self.manifest_path.display()))?,
            )
            .internal("serialized JSON manifest is UTF-8")?,
        };
        write_atomic(&self.manifest_path, text.as_bytes())?;
        self.manifest_text = Some(text);
        self.manifest_edits.clear();
        Ok(())
    }

    /// Write a manifest that has no file yet, in full.
    pub(super) fn write_new_manifest(&mut self, manifest: Manifest) -> Result<()> {
        let bytes = self
            .manifest_format
            .serialize(&manifest)
            .internal(format!("serialize {}", self.manifest_path.display()))?;
        write_atomic(&self.manifest_path, &bytes)?;
        self.manifest_text =
            Some(String::from_utf8(bytes).internal("serialized manifest is UTF-8")?);
        self.manifest = Some(manifest);
        self.manifest_edits.clear();
        Ok(())
    }

    pub(super) fn write_ledger(&self) -> Result<PathBuf> {
        let manifest = self.manifest()?;
        let path = self.repo.join(&manifest.documents.ledger);
        let rendered = ledger::render(manifest).internal("render patch ledger")?;
        write_atomic(&path, rendered.as_bytes())?;
        Ok(path)
    }

    /// Writes the manifest and regenerates every generated document: the
    /// ledger and each source patch export. Every command that changes the
    /// bookkeeping patch writes all of them, so no generated file is left in
    /// the form an older forkctl wrote.
    pub(super) fn write_generated(&mut self) -> Result<Vec<PathBuf>> {
        self.write_manifest()?;
        let exports = self.write_exports()?;
        let ledger = self.write_ledger()?;
        Ok(iter::once(self.manifest_path.clone())
            .chain(iter::once(ledger))
            .chain(exports)
            .collect())
    }

    /// Runs the full check that ends an operation whose commits are already
    /// written. A failure records `phase` and next actions that name the fix,
    /// `resume`, and `operation abort --yes`, so the operation never stops
    /// without a way forward.
    pub(super) fn check_written_operation(
        &self,
        operation: &OperationState,
        allow_active: bool,
        phase: &str,
        resume: &str,
    ) -> Result<CheckResult> {
        let error = match self.check_repository(allow_active) {
            Ok(check) => return Ok(check),
            Err(error) => error,
        };
        let mut operation = operation.clone();
        operation.phase = phase.into();
        let fix = if phase == "checking" {
            "fix what the check reported: stage paths a hook rewrote that the patch owns, and restore the others"
        } else {
            "fix what the check reported: restore or remove paths a hook left dirty; the commits are already written"
        };
        operation.next_actions = vec![
            fix.into(),
            resume.into(),
            "or discard the operation: mise run fork operation abort --yes".into(),
        ];
        if let Err(write_error) = self.write_operation(&operation) {
            return Err(error.context(format!(
                "could not record the recovery: {write_error}; fix that write failure and what the check reported, then run {resume}, or mise run fork operation abort --yes"
            )));
        }
        Err(error)
    }

    pub(super) fn refresh_bookkeeping(&self, paths: &[PathBuf]) -> Result<()> {
        let manifest = self.manifest()?;
        let mut relative = paths
            .iter()
            .map(|path| relative_to(&self.repo, path))
            .collect::<Result<Vec<_>>>()?;
        relative.sort();
        relative.dedup();
        if relative.is_empty() {
            return Ok(());
        }
        let mut add_args = vec![OsString::from("add"), OsString::from("--")];
        add_args.extend(relative.iter().cloned().map(OsString::from));
        run(&self.repo, "git", add_args)?;
        let mut diff_args = vec![
            OsString::from("diff"),
            OsString::from("--cached"),
            OsString::from("--quiet"),
            OsString::from("--"),
        ];
        diff_args.extend(relative.into_iter().map(OsString::from));
        if !succeeds(&self.repo, "git", diff_args)? {
            let previous_active = self.read_active()?;
            self.write_active(&ActivePatchState::Existing {
                patch: manifest.bookkeeping_patch.clone(),
            })?;
            let refresh_result = run(
                &self.repo,
                "stg",
                ["refresh", "--patch", &manifest.bookkeeping_patch, "--index"],
            );
            match previous_active {
                Some(active) => self.write_active(&active)?,
                None => self.clear_active()?,
            }
            refresh_result?;
        }
        Ok(())
    }

    pub(super) fn downstream_ref(&self) -> Result<String> {
        Ok(format!("refs/heads/{}", self.manifest()?.downstream.branch))
    }

    pub(super) fn remote_ref_sha(&self, remote: &str, git_ref: &str) -> Result<String> {
        let line = capture(
            &self.repo,
            "git",
            ["ls-remote", "--exit-code", remote, git_ref],
        )?;
        let mut fields = line.split_whitespace();
        let sha = fields
            .next()
            .ok_or_else(|| AppError::internal_message("remote ref output has no SHA"))?;
        if fields.next() != Some(git_ref) {
            return Err(AppError::internal_message(format!(
                "unexpected remote ref output: {line}"
            )));
        }
        Ok(sha.to_string())
    }

    /// The SHA of `git_ref` on `remote`, or `None` when the remote has no such
    /// ref.
    pub(super) fn remote_ref_sha_if_present(
        &self,
        remote: &str,
        git_ref: &str,
    ) -> Result<Option<String>> {
        let output = capture(&self.repo, "git", ["ls-remote", remote, git_ref])?;
        Ok(output.lines().find_map(|line| {
            let (sha, name) = line.split_once(char::is_whitespace)?;
            (name.trim() == git_ref).then(|| sha.to_string())
        }))
    }

    pub(super) fn downstream_sha(&self) -> Result<String> {
        let manifest = self.manifest()?;
        self.remote_ref_sha(&manifest.downstream.remote, &self.downstream_ref()?)
    }

    pub(super) fn downstream_tracking_sha(&self) -> Result<String> {
        let manifest = self.manifest()?;
        capture(
            &self.repo,
            "git",
            [
                "rev-parse",
                &format!(
                    "refs/remotes/{}/{}",
                    manifest.downstream.remote, manifest.downstream.branch
                ),
            ],
        )
    }

    pub(super) fn git_private_path(&self, relative: &str) -> Result<PathBuf> {
        git_private_path(&self.repo, relative)
    }

    pub(super) fn active_path(&self) -> Result<PathBuf> {
        self.git_private_path("forkctl/active.json")
    }

    pub(super) fn operation_path(&self) -> Result<PathBuf> {
        self.git_private_path("forkctl/operation.json")
    }

    pub(super) fn operation_manifest_snapshot_path(&self) -> Result<PathBuf> {
        self.git_private_path("forkctl/manifest.json")
    }

    /// The tracked manifest text an operation's edits apply to.
    fn operation_manifest_source_path(&self) -> Result<PathBuf> {
        self.git_private_path("forkctl/manifest.source")
    }

    fn remove_operation_manifest_snapshot(&self) -> Result<()> {
        remove_optional(&self.operation_manifest_snapshot_path()?)?;
        remove_optional(&self.operation_manifest_source_path()?)
    }

    pub(super) fn snapshot_workspace_bootstrap(&self) -> Result<()> {
        snapshot_workspace_bootstrap(&self.repo)
    }

    pub(super) fn clear_restored_workspace_bootstrap(&self) -> Result<()> {
        clear_restored_workspace_bootstrap(&self.repo)
    }

    pub(super) fn read_active(&self) -> Result<Option<ActivePatchState>> {
        read_optional_json(&self.active_path()?)
    }

    pub(super) fn write_active(&self, state: &ActivePatchState) -> Result<()> {
        write_json_atomic(&self.active_path()?, state)
    }

    pub(super) fn clear_active(&self) -> Result<()> {
        remove_optional(&self.active_path()?)
    }

    pub(super) fn read_operation(&self) -> Result<Option<OperationState>> {
        read_optional_json(&self.operation_path()?)
    }

    pub(super) fn load_operation_manifest(&mut self) -> Result<()> {
        if self.manifest.is_some() {
            return Ok(());
        }
        let snapshot = self.operation_manifest_snapshot_path()?;
        let bytes = fs::read(&snapshot).internal(format!(
            "read operation manifest snapshot {}",
            snapshot.display()
        ))?;
        let manifest: Manifest = serde_json::from_slice(&bytes).internal(format!(
            "parse operation manifest snapshot {}",
            snapshot.display()
        ))?;
        manifest
            .validate(&self.repo, &self.manifest_path)
            .internal("validate operation manifest snapshot")?;
        let source = self.operation_manifest_source_path()?;
        self.manifest_text = match fs::read_to_string(&source) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => {
                return Err(AppError::internal(
                    error,
                    format!("read operation manifest source {}", source.display()),
                ));
            }
        };
        self.manifest = Some(manifest);
        self.manifest_error = None;
        self.manifest_edits.clear();
        Ok(())
    }

    pub(super) fn write_operation(&self, state: &OperationState) -> Result<()> {
        write_json_atomic(&self.operation_path()?, state)
    }

    pub(super) fn clear_operation(&self) -> Result<()> {
        remove_optional(&self.operation_path()?)
    }

    pub(super) fn complete_local_operation(&self, operation: &OperationState) -> Result<()> {
        run(
            &self.repo,
            "git",
            ["tag", "--delete", &operation.recovery.tag],
        )?;
        if let Some(recovery) = &operation.publication_recovery {
            run(&self.repo, "git", ["tag", "--delete", &recovery.tag])?;
        }
        self.remove_operation_manifest_snapshot()?;
        self.clear_operation()
    }

    pub(super) fn complete_published_operation(&self) -> Result<()> {
        self.remove_operation_manifest_snapshot()?;
        self.clear_operation()
    }

    pub(super) fn append_bridge_stack_tip(&self, revision: &str) -> Result<Option<String>> {
        Ok(self
            .append_bridge_parents(revision)?
            .map(|(stack_tip, _)| stack_tip))
    }

    pub(super) fn append_bridge_parents(&self, revision: &str) -> Result<Option<(String, String)>> {
        let subject = capture(&self.repo, "git", ["show", "-s", "--format=%s", revision])?;
        if !subject.starts_with(APPEND_BRIDGE_MESSAGE_PREFIX) {
            return Ok(None);
        }
        let parents = capture(
            &self.repo,
            "git",
            ["rev-list", "--parents", "-n", "1", revision],
        )?
        .split_whitespace()
        .skip(1)
        .map(str::to_string)
        .collect::<Vec<_>>();
        if parents.len() != 2 {
            return Ok(None);
        }
        let bridge_tree = capture(
            &self.repo,
            "git",
            ["rev-parse", &format!("{revision}^{{tree}}")],
        )?;
        let stack_tip = &parents[0];
        let stack_tree = capture(
            &self.repo,
            "git",
            ["rev-parse", &format!("{stack_tip}^{{tree}}")],
        )?;
        Ok((stack_tree == bridge_tree).then(|| (stack_tip.clone(), parents[1].clone())))
    }

    pub(super) fn normalize_append_bridge_head(&self) -> Result<Option<String>> {
        let head = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        let Ok(top) = capture(&self.repo, "stg", ["top"]) else {
            return Ok(None);
        };
        let Ok(stack_tip) = capture(&self.repo, "stg", ["id", &top]) else {
            return Ok(None);
        };
        if head == stack_tip
            || self.append_bridge_stack_tip(&head)?.as_deref() != Some(stack_tip.as_str())
        {
            return Ok(None);
        }
        run(&self.repo, "git", ["reset", "--soft", &stack_tip])?;
        Ok(Some(stack_tip))
    }

    pub(super) fn create_operation(
        &self,
        command: JournalCommand,
        target: Option<BaseTarget>,
    ) -> Result<OperationState> {
        self.require_no_operation()?;
        if !self.manifest_edits.is_empty() {
            return Err(AppError::internal_message(
                "manifest edits are pending at operation start",
            ));
        }
        self.normalize_append_bridge_head()?;
        let manifest = self.manifest()?;
        let expected_remote_sha = self.downstream_sha()?;
        let old_base = capture(&self.repo, "stg", ["id", "{base}"])?;
        let old_tip = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        let old_patches = manifest
            .patches
            .iter()
            .map(|patch| {
                Ok(PatchCommitEvidence {
                    name: patch.name.clone(),
                    commit: self.patch_commit(&patch.name)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .internal("system clock is before Unix epoch")?;
        let short = old_tip
            .get(..12)
            .ok_or_else(|| AppError::internal_message("old tip is not a full SHA"))?;
        let id = format!("{}-{short}", epoch.as_nanos());
        let (tag, tag_object) = self.create_recovery_tag(&id, &old_tip, &format!("{command:?}"))?;
        let snapshot = self.operation_manifest_snapshot_path()?;
        let snapshot_bytes = serde_json::to_vec_pretty(manifest)
            .internal("serialize operation manifest snapshot")?;
        write_atomic(&snapshot, &snapshot_bytes)?;
        if let Some(text) = &self.manifest_text {
            write_atomic(&self.operation_manifest_source_path()?, text.as_bytes())?;
        }
        self.snapshot_workspace_bootstrap()?;
        Ok(OperationState {
            schema: SCHEMA,
            id,
            command,
            phase: "prepared".into(),
            started_at_unix_ms: epoch.as_millis(),
            expected_remote_sha,
            old_base: old_base.clone(),
            old_tip: old_tip.clone(),
            old_patches,
            recovery: RecoveryEvidence {
                tag,
                tag_object,
                old_base,
                old_tip,
            },
            publication_recovery: None,
            intent: None,
            target,
            new_base: None,
            new_tip: None,
            report: None,
            next_actions: Vec::new(),
        })
    }

    pub(super) fn create_recovery_tag(
        &self,
        id: &str,
        commit: &str,
        purpose: &str,
    ) -> Result<(String, String)> {
        let tag = format!("{}/{id}", self.manifest()?.downstream.recovery_tag_prefix);
        run(
            &self.repo,
            "git",
            [
                "tag",
                "-a",
                &tag,
                "-m",
                &format!("forkctl recovery for {purpose}"),
                commit,
            ],
        )?;
        let tag_object = capture(
            &self.repo,
            "git",
            ["rev-parse", &format!("refs/tags/{tag}")],
        )?;
        Ok((tag, tag_object))
    }

    pub(super) fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool> {
        succeeds(
            &self.repo,
            "git",
            ["merge-base", "--is-ancestor", ancestor, descendant],
        )
    }

    pub(super) fn local_tag_object(&self, tag: &str) -> Option<String> {
        capture(
            &self.repo,
            "git",
            ["rev-parse", &format!("refs/tags/{tag}")],
        )
        .ok()
    }

    pub(super) fn file_object_id(&self, path: &Path) -> Result<String> {
        capture(
            &self.repo,
            "git",
            [OsStr::new("hash-object"), path.as_os_str()],
        )
    }
}

pub(super) fn recovery_id(commit: &str) -> Result<String> {
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .internal("system clock is before Unix epoch")?;
    let short = commit
        .get(..12)
        .ok_or_else(|| AppError::internal_message("commit is not a full SHA"))?;
    Ok(format!("{}-{short}", epoch.as_nanos()))
}

#[derive(Default)]
pub(super) struct WorktreeInventory {
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
}

/// The remote-tracking ref that mirrors the declared upstream branch.
pub(super) fn upstream_tracking_ref(upstream: &Upstream) -> Result<String> {
    let branch = upstream
        .fetch_ref
        .strip_prefix("refs/heads/")
        .ok_or_else(|| AppError::internal_message("validated upstream branch ref"))?;
    Ok(format!("refs/remotes/{}/{branch}", upstream.remote))
}

pub(super) fn fetch_upstream(repo: &Path, upstream: &Upstream, quiet: bool) -> Result<()> {
    let destination = upstream_tracking_ref(upstream)?;
    let refspec = format!("+{}:{destination}", upstream.fetch_ref);
    let mut args = vec!["fetch"];
    if quiet {
        args.push("--quiet");
    }
    args.extend(["--no-tags", upstream.remote.as_str(), refspec.as_str()]);
    run(repo, "git", args)
}

pub(super) fn resolve_target(repo: &Path, remote: &str, selector: &str) -> Result<BaseTarget> {
    if selector.trim().is_empty() {
        return Err(DomainError::invalid_request("target is required").into());
    }
    let target_type = if manifest::is_full_sha(selector) {
        TargetType::Commit
    } else if selector.starts_with("refs/heads/") {
        TargetType::Branch
    } else if selector.starts_with("refs/tags/") {
        TargetType::Tag
    } else {
        return Err(DomainError::invalid_request(
            "target must be a full refs/heads ref, refs/tags ref, or commit SHA",
        )
        .into());
    };
    run(repo, "git", ["fetch", "--no-tags", remote, selector])?;
    let commit = capture(repo, "git", ["rev-parse", "FETCH_HEAD^{commit}"])?;
    let tag_object = if target_type == TargetType::Tag {
        let line = capture(repo, "git", ["ls-remote", "--exit-code", remote, selector])?;
        let object = line
            .split_whitespace()
            .next()
            .ok_or_else(|| AppError::internal_message("remote tag output has no object"))?
            .to_string();
        (capture(repo, "git", ["cat-file", "-t", &object])? == "tag").then_some(object)
    } else {
        None
    };
    let target = BaseTarget {
        target_type,
        selector: if target_type == TargetType::Commit {
            commit.clone()
        } else {
            selector.to_string()
        },
        commit,
        tag_object,
    };
    target.validate().internal("validate resolved target")?;
    Ok(target)
}

/// Name `forkctl upgrade` when an unreadable manifest is schema 1. Goes with
/// `crate::manifest_upgrade`.
fn earlier_schema_hint(format: ManifestFormat, text: &str, path: &Path) -> Option<String> {
    let schema = manifest_upgrade::declared_schema(format, text, path).ok()?;
    (schema == u64::from(EARLIER_SCHEMA)).then(|| {
        format!(
            "{} is manifest schema {schema}, which an earlier forkctl wrote; run mise run fork upgrade",
            path.display()
        )
    })
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::internal_message("output path has no parent"))?;
    fs::create_dir_all(parent).internal(format!("create {}", parent.display()))?;
    let mut temporary = NamedTempFile::new_in(parent)
        .internal(format!("create temporary file in {}", parent.display()))?;
    temporary
        .write_all(bytes)
        .internal(format!("write temporary file for {}", path.display()))?;
    temporary
        .as_file_mut()
        .sync_all()
        .internal(format!("sync temporary file for {}", path.display()))?;
    temporary
        .persist(path)
        .internal(format!("persist {}", path.display()))?;
    Ok(())
}

fn write_json_atomic(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let mut bytes =
        serde_json::to_vec_pretty(value).internal(format!("serialize {}", path.display()))?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

fn read_optional_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).internal(format!("parse {}", path.display()))?,
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(AppError::internal(
            error,
            format!("read {}", path.display()),
        )),
    }
}

fn remove_optional(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::internal(
            error,
            format!("remove {}", path.display()),
        )),
    }
}

fn relative_to(repo: &Path, path: &Path) -> Result<String> {
    Ok(path
        .strip_prefix(repo)
        .internal(format!(
            "make {} relative to {}",
            path.display(),
            repo.display()
        ))?
        .to_string_lossy()
        .into_owned())
}

fn git_private_path(repo: &Path, relative: &str) -> Result<PathBuf> {
    let path = PathBuf::from(capture(repo, "git", ["rev-parse", "--git-path", relative])?);
    Ok(if path.is_absolute() {
        path
    } else {
        repo.join(path)
    })
}

const WORKSPACE_BOOTSTRAP_FILES: &[&str] = &["mise.toml", "mise.lock"];

fn snapshot_workspace_bootstrap(repo: &Path) -> Result<()> {
    let dir = git_private_path(repo, "forkctl/workspace")?;
    fs::create_dir_all(&dir).internal(format!("create {}", dir.display()))?;
    for name in WORKSPACE_BOOTSTRAP_FILES {
        let src = repo.join(name);
        if src.is_file() {
            fs::copy(&src, dir.join(name)).internal(format!("snapshot {}", src.display()))?;
        }
    }
    Ok(())
}

fn restored_list_path(dir: &Path) -> PathBuf {
    dir.join("restored")
}

fn restore_workspace_bootstrap(repo: &Path) {
    let Ok(dir) = git_private_path(repo, "forkctl/workspace") else {
        return;
    };
    if !dir.is_dir() {
        return;
    }
    let mut restored = Vec::new();
    for name in WORKSPACE_BOOTSTRAP_FILES {
        let dest = repo.join(name);
        let src = dir.join(name);
        if !dest.exists() && src.is_file() && fs::copy(&src, &dest).is_ok() {
            restored.push((*name).to_string());
        }
    }
    if !restored.is_empty() {
        let _ = fs::write(restored_list_path(&dir), restored.join("\n"));
    }
}

fn clear_restored_workspace_bootstrap(repo: &Path) -> Result<()> {
    let dir = git_private_path(repo, "forkctl/workspace")?;
    let list = restored_list_path(&dir);
    if !list.is_file() {
        return Ok(());
    }
    let contents = fs::read_to_string(&list).internal(format!("read {}", list.display()))?;
    for name in contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let dest = repo.join(name);
        if dest.is_file() {
            fs::remove_file(&dest)
                .internal(format!("remove restored bootstrap {}", dest.display()))?;
        }
    }
    fs::remove_file(&list).internal(format!("remove {}", list.display()))?;
    Ok(())
}

fn nonempty_lines(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}
