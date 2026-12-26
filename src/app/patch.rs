use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::slice;

use ctl_core::text::StrExt;
use tempfile::NamedTempFile;

use super::App;
use super::check::ActivePatchRule;
use super::operation::{BridgeNormalization, PatchDeactivation, PatchTransition};
use super::status::{display_paths, series};
use crate::error::{AppError, AppResult as Result, DomainError, InternalResultExt as _};
use crate::manifest::{DisabledPatch, HistoryEvent, Manifest, Patch, PatchLayer};
use crate::manifest_edit::ManifestEdit;
use crate::process;
use crate::process::{capture, run};
use crate::protocol::{
    CaptureSource, CheckEdit, CommandResult, ExecutionMode, MutationPlan, PatchCreateArgs,
    PatchCreateResult, PatchEditArgs, PatchEditResult, PatchFinishResult, PatchListResult,
    PatchRefreshArgs, PatchRefreshResult, PatchSelectResult, PatchShowResult, PatchSummary,
    PatchTarget, PatchTransitionArgs, PatchTransitionResult, ScopeEdit,
};
use crate::state::{ActivePatchState, JournalCommand, OperationIntent, OperationState};

impl App {
    pub(crate) fn patch_list(&self) -> Result<PatchListResult> {
        let active = self.read_active()?;
        let applied = series(self, "--applied");
        let unapplied = series(self, "--unapplied");
        let patches = self
            .manifest()?
            .patches
            .iter()
            .map(|patch| PatchSummary {
                name: patch.name.clone(),
                layer: patch.layer,
                state: if applied.contains(&patch.name) {
                    "applied".into()
                } else if unapplied.contains(&patch.name) {
                    "unapplied".into()
                } else {
                    "missing".into()
                },
                commit: self.patch_commit(&patch.name).ok(),
                active: active
                    .as_ref()
                    .is_some_and(|value| value.name() == patch.name),
            })
            .chain(
                self.manifest()?
                    .disabled_patches
                    .iter()
                    .map(|record| PatchSummary {
                        name: record.patch.name.clone(),
                        layer: record.patch.layer,
                        state: "disabled".into(),
                        commit: Some(record.commit.clone()),
                        active: false,
                    }),
            )
            .collect();
        Ok(PatchListResult {
            patches,
            active_patch: active,
        })
    }

    pub(crate) fn patch_show(&self, target: &PatchTarget) -> Result<PatchShowResult> {
        if let Some(name) = target.patch.as_deref()
            && let Some(record) = self
                .manifest()?
                .disabled_patches
                .iter()
                .find(|record| record.patch.name == name)
        {
            return Ok(PatchShowResult {
                patch: record.patch.clone(),
                commit: Some(record.commit.clone()),
                changed_paths: self.patch_paths(&record.commit)?,
                export: None,
                active: false,
            });
        }
        let (name, patch) = self.resolve_patch(target.patch.as_deref())?;
        let active = self
            .read_active()?
            .is_some_and(|value| value.name() == name);
        let commit = self.patch_commit(&name).ok();
        let changed_paths = commit
            .as_deref()
            .map_or_else(|| Ok(Vec::new()), |commit| self.patch_paths(commit))?;
        let export = self
            .manifest()?
            .patches
            .iter()
            .position(|candidate| candidate.name == name)
            .and_then(|index| self.manifest().ok()?.export_path(index, &patch));
        Ok(PatchShowResult {
            patch,
            commit,
            changed_paths,
            export,
            active,
        })
    }

    pub(crate) fn patch_create(
        &self,
        args: PatchCreateArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        self.require_no_operation()?;
        self.require_no_active_patch()?;
        let patch: Patch = args.into();
        patch
            .validate()
            .map_err(|error| DomainError::invalid_request(error.to_string()))?;
        if self.manifest()?.patch(&patch.name).is_some() {
            return Err(DomainError::invalid_request(format!(
                "patch already exists: {}",
                patch.name
            ))
            .into());
        }
        let state = ActivePatchState::Draft { metadata: patch };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "patch.create".into(),
                reads: vec![self.manifest_path.display().to_string()],
                writes: vec![self.active_path()?.display().to_string()],
                hooks: Vec::new(),
                ref_updates: Vec::new(),
                paths: Vec::new(),
                requires_confirmation: false,
            }));
        }
        self.write_active(&state)?;
        Ok(CommandResult::PatchCreate(PatchCreateResult {
            active_patch: state,
        }))
    }

    pub(crate) fn patch_select(&self, name: &str, mode: ExecutionMode) -> Result<CommandResult> {
        self.require_no_operation()?;
        if self.manifest()?.patch(name).is_none() {
            return Err(DomainError::patch_not_found(
                name,
                self.manifest()?.patch_names(),
                self.read_active()?.map(|active| active.name().to_owned()),
            )
            .into());
        }
        let previous = self.read_active()?;
        let active = ActivePatchState::Existing {
            patch: name.to_owned(),
        };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "patch.select".into(),
                reads: vec![self.manifest_path.display().to_string()],
                writes: vec![self.active_path()?.display().to_string()],
                hooks: Vec::new(),
                ref_updates: Vec::new(),
                paths: Vec::new(),
                requires_confirmation: false,
            }));
        }
        self.write_active(&active)?;
        Ok(CommandResult::PatchSelect(PatchSelectResult {
            previous,
            active_patch: active,
        }))
    }

    pub(crate) fn patch_edit(
        &mut self,
        args: PatchEditArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        self.require_clean()?;
        self.require_declared_branch()?;
        self.require_no_operation()?;
        let (name, mut patch) = self.resolve_patch(args.patch.as_deref())?;
        let Some(old_layer) = self.manifest()?.patch(&name).map(|patch| patch.layer) else {
            return Err(DomainError::invalid_request(
                "draft metadata is edited by recreating the draft",
            )
            .into());
        };
        let old_commit = self.patch_commit(&name)?;
        if let Some(layer) = args.layer {
            patch.layer = layer;
        }
        if let Some(value) = args.purpose {
            patch.purpose = value;
        }
        if let Some(value) = args.upstream_status {
            patch.upstream_status = value;
        }
        if let Some(value) = args.drop_when {
            patch.drop_when = value;
        }
        if let Some(trailers) = args.trailers {
            patch.trailers = trailers;
        }
        if let Some(scope) = args.scope {
            match scope {
                ScopeEdit::Set { patterns } => patch.scope = patterns,
                ScopeEdit::AddRemove { add, remove } => {
                    let remove = remove.into_iter().collect::<HashSet<_>>();
                    patch.scope.retain(|pattern| !remove.contains(pattern));
                    for pattern in add {
                        if !patch.scope.contains(&pattern) {
                            patch.scope.push(pattern);
                        }
                    }
                }
            }
        }
        if let Some(edit) = args.checks {
            apply_check_edit(&mut patch, edit);
        }
        patch
            .validate()
            .map_err(|error| DomainError::invalid_request(error.to_string()))?;
        self.require_scope_covers_commit(&patch, &old_commit)?;
        let (proposed, edits) = self.proposed_manifest_with_patch(patch.clone(), old_layer)?;
        let plan = MutationPlan {
            command: "patch.edit".into(),
            reads: vec![self.manifest_path.display().to_string(), old_commit.clone()],
            writes: vec![name.clone(), self.manifest_path.display().to_string()],
            hooks: vec!["commit-msg via stg edit".into()],
            ref_updates: Vec::new(),
            paths: patch.scope.clone(),
            requires_confirmation: false,
        };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(plan));
        }
        let mut operation = self.create_operation(JournalCommand::PatchEdit, None)?;
        operation.phase = "editing".into();
        operation.intent = Some(OperationIntent::Edit {
            patch: patch.clone(),
        });
        self.write_operation(&operation)?;
        let mutation = if old_layer == patch.layer {
            run(
                &self.repo,
                "stg",
                ["edit", &name, "--message", &patch.message()],
            )
        } else {
            self.reorder_series(&proposed).and_then(|()| {
                run(
                    &self.repo,
                    "stg",
                    ["edit", &name, "--message", &patch.message()],
                )
            })
        };
        if let Err(error) = mutation {
            operation.phase = "conflict".into();
            operation.next_actions = vec![
                "resolve conflict content".into(),
                "git add --update".into(),
                "forkctl operation continue".into(),
            ];
            self.write_operation(&operation)?;
            return Err(error.context(format!(
                "patch edit stopped; recovery tag {}; resolve the StGit operation and continue",
                operation.recovery.tag
            )));
        }
        self.finish_patch_edit(&operation, edits, patch, old_commit)
    }

    /// Runs an `stg` step of `operation continue`. When the step stops on a
    /// conflict, such as while `stg` pushes the patches above, it records phase
    /// `conflict`, so the next continue refreshes the top patch, which owns the
    /// resolution. Any other failure keeps the phase.
    fn continue_stg(&self, operation: &OperationState, args: &[&str]) -> Result<()> {
        let Err(error) = run(&self.repo, "stg", args) else {
            return Ok(());
        };
        let unmerged = match capture(
            &self.repo,
            "git",
            ["diff", "--name-only", "--diff-filter=U"],
        ) {
            Ok(unmerged) => unmerged,
            Err(check) => {
                return Err(error.context(format!("could not check for unmerged paths: {check}")));
            }
        };
        if !unmerged.is_empty() {
            let mut operation = operation.clone();
            operation.phase = "conflict".into();
            operation.next_actions = vec![
                "resolve conflict content".into(),
                "git add --update".into(),
                "mise run fork operation continue".into(),
            ];
            if let Err(write) = self.write_operation(&operation) {
                return Err(error.context(format!("could not record the conflict: {write}")));
            }
        }
        Err(error)
    }

    /// Refuses a scope that no longer owns every path `commit` changes, before
    /// any write, so the final check cannot fail on it.
    fn require_scope_covers_commit(&self, patch: &Patch, commit: &str) -> Result<()> {
        let uncovered = self
            .patch_paths(commit)?
            .into_iter()
            .filter(|path| !patch.owns(path))
            .collect::<Vec<_>>();
        if uncovered.is_empty() {
            return Ok(());
        }
        Err(DomainError::invalid_request(format!(
            "the scope of patch {} must still cover every path it changes; uncovered: {}",
            patch.name,
            uncovered.join(", ")
        ))
        .into())
    }

    pub(super) fn continue_patch_edit(
        &mut self,
        operation: &OperationState,
        patch: Patch,
    ) -> Result<CommandResult> {
        // The manifest still holds the pre-edit entry, so its layer is the old
        // layer.
        let old_layer = self
            .manifest()?
            .patch(&patch.name)
            .map_or(patch.layer, |existing| existing.layer);
        let (proposed, edits) = self.proposed_manifest_with_patch(patch.clone(), old_layer)?;
        let conflicts = capture(
            &self.repo,
            "git",
            ["diff", "--name-only", "--diff-filter=U"],
        )?;
        if !conflicts.is_empty() {
            return Err(DomainError::operation_conflict(
                format!(
                    "unresolved paths remain: {}",
                    conflicts.lines().collect::<Vec<_>>().join(", ")
                ),
                Some(operation),
            )
            .into());
        }
        if !process::succeeds(&self.repo, "git", ["diff", "--cached", "--quiet"])? {
            if operation.phase == "conflict" {
                // A conflict stopped StGit at the top patch it was pushing.
                self.continue_stg(operation, &["refresh", "--index"])?;
            } else {
                // After the final check, the top is the bookkeeping patch, so
                // staged paths go to the edited patch by name.
                self.continue_stg(operation, &["refresh", "--patch", &patch.name, "--index"])?;
            }
        }
        if capture(&self.repo, "stg", ["series", "--unapplied", "--count"])? != "0" {
            self.continue_stg(operation, &["push", "--all"]).map_err(|error| {
                error.context(
                    "patch edit continuation stopped while restoring applied patches; resolve and continue again",
                )
            })?;
        }
        let expected = proposed.patch_names();
        if self.stg_series()? != expected {
            return Err(DomainError::operation_conflict(
                "patch edit is incomplete; finish the StGit operation before continuing",
                Some(operation),
            )
            .into());
        }
        let old_commit = operation
            .old_patches
            .iter()
            .find(|evidence| evidence.name == patch.name)
            .map(|evidence| evidence.commit.clone())
            .ok_or_else(|| {
                DomainError::operation_conflict(
                    "patch edit journal has no old commit evidence",
                    Some(operation),
                )
            })?;
        self.finish_patch_edit(operation, edits, patch, old_commit)
    }

    fn finish_patch_edit(
        &mut self,
        operation: &OperationState,
        edits: Vec<ManifestEdit>,
        patch: Patch,
        old_commit: String,
    ) -> Result<CommandResult> {
        self.edit_manifest(edits)?;
        let generated = self.write_generated()?;
        self.refresh_bookkeeping(&generated)?;
        let new_commit = self.patch_commit(&patch.name)?;
        let check = self.check_written_operation(
            operation,
            ActivePatchRule::Allow,
            "checking",
            "mise run fork operation continue",
        )?;
        self.complete_local_operation(operation)?;
        Ok(CommandResult::PatchEdit(PatchEditResult {
            patch,
            old_commit,
            new_commit,
            generated_paths: display_paths(&self.repo, &generated),
            check,
        }))
    }

    fn proposed_manifest_with_patch(
        &self,
        patch: Patch,
        old_layer: PatchLayer,
    ) -> Result<(Manifest, Vec<ManifestEdit>)> {
        let manifest = self.manifest()?;
        manifest.patch(&patch.name).ok_or_else(|| {
            DomainError::patch_not_found(
                &patch.name,
                manifest.patch_names(),
                self.read_active()
                    .ok()
                    .flatten()
                    .map(|active| active.name().to_owned()),
            )
        })?;
        // Only a layer change repositions a patch; an in-place edit must not
        // move it, or the declared order would diverge from the series
        // StGit still holds.
        let edits = if old_layer == patch.layer {
            vec![ManifestEdit::ReplacePatch(patch)]
        } else {
            let remove = ManifestEdit::RemovePatch {
                name: patch.name.clone(),
            };
            let index = manifest
                .edited(slice::from_ref(&remove))
                .insertion_index(&patch);
            vec![remove, ManifestEdit::InsertPatch { index, patch }]
        };
        let proposed = manifest.edited(&edits);
        proposed
            .validate(&self.repo, &self.manifest_path)
            .map_err(|error| DomainError::invalid_request(error.to_string()))?;
        Ok((proposed, edits))
    }

    fn reorder_series(&self, manifest: &Manifest) -> Result<()> {
        let mut series = NamedTempFile::new_in(&self.repo)
            .internal(format!("create series file in {}", self.repo.display()))?;
        for patch in &manifest.patches {
            writeln!(series, "{}", patch.name).internal("write temporary StGit series")?;
        }
        series.flush().internal("flush temporary StGit series")?;
        run(
            &self.repo,
            "stg",
            [
                OsStr::new("float"),
                OsStr::new("--series"),
                series.path().as_os_str(),
            ],
        )
    }

    pub(crate) fn patch_refresh(
        &mut self,
        args: PatchRefreshArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        self.require_declared_branch()?;
        self.require_no_operation()?;
        let active = self.require_active_patch()?;
        let (name, patch) = self.resolve_patch(args.patch.as_deref())?;
        if active.name() != name {
            return Err(DomainError::invalid_request(format!(
                "requested patch {name} is not active"
            ))
            .into());
        }
        let above = self.patches_above(&name)?;
        if !above.is_empty() && !args.rewrite_below {
            return Err(DomainError::rewrite_below_required(&name, &above).into());
        }
        let capture_paths = self.capture_paths(&patch, &args.capture)?;
        if capture_paths.is_empty() {
            return Err(DomainError::capture_conflict("no changes selected for capture").into());
        }
        let plan = MutationPlan {
            command: "patch.refresh".into(),
            reads: vec![
                "Git index/worktree".into(),
                self.manifest_path.display().to_string(),
            ],
            writes: vec![
                name.clone(),
                self.manifest_path.display().to_string(),
                self.manifest()?.documents.ledger.clone(),
                self.manifest()?.documents.exports.clone(),
            ],
            hooks: vec!["pre-commit via stg refresh".into()],
            ref_updates: Vec::new(),
            paths: capture_paths.clone(),
            requires_confirmation: false,
        };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(plan));
        }
        let old_commit = self.patch_commit(&name).ok();
        let mut operation = self.create_operation(JournalCommand::PatchRefresh, None)?;
        operation.phase = "refreshing".into();
        operation.intent = Some(OperationIntent::Refresh {
            patch: patch.clone(),
            capture: args.capture.clone(),
            captured_paths: capture_paths.clone(),
        });
        self.write_operation(&operation)?;
        let mutation = self
            .stage_capture(&capture_paths, &args.capture)
            .and_then(|()| {
                if matches!(active, ActivePatchState::Draft { metadata: _ }) {
                    let insertion = self.manifest()?.insertion_index(&patch);
                    run(
                        &self.repo,
                        "stg",
                        [
                            "new",
                            "--message",
                            &patch.message(),
                            "--refresh",
                            "--index",
                            &name,
                        ],
                    )?;
                    let target = self
                        .manifest()?
                        .patches
                        .get(insertion)
                        .ok_or_else(|| AppError::internal_message("insertion patch is missing"))?
                        .name
                        .clone();
                    run(&self.repo, "stg", ["sink", "--below", &target, &name])
                } else {
                    run(&self.repo, "stg", ["refresh", "--patch", &name, "--index"])
                }
            });
        if let Err(error) = mutation {
            operation.phase = "conflict".into();
            operation.next_actions = vec![
                "resolve conflict content".into(),
                "git add --update".into(),
                "mise run fork operation continue".into(),
                "if mise.toml is missing: mise x packslip:victor-software-house/forkctl -- forkctl operation continue".into(),
            ];
            self.write_operation(&operation)?;
            return Err(error.context(format!(
                "patch refresh stopped; recovery tag {}; resolve the StGit operation and continue",
                operation.recovery.tag
            )));
        }
        self.finish_patch_refresh(&operation, patch, args.capture, capture_paths, old_commit)
    }

    pub(super) fn continue_patch_refresh(
        &mut self,
        operation: &OperationState,
        patch: Patch,
        capture_source: CaptureSource,
        captured_paths: Vec<String>,
        bridge_normalization: BridgeNormalization,
    ) -> Result<CommandResult> {
        let conflicts = capture(
            &self.repo,
            "git",
            ["diff", "--name-only", "--diff-filter=U"],
        )?;
        if !conflicts.is_empty() {
            return Err(DomainError::operation_conflict(
                format!(
                    "unresolved paths remain: {}",
                    conflicts.lines().collect::<Vec<_>>().join(", ")
                ),
                Some(operation),
            )
            .into());
        }
        if !process::succeeds(&self.repo, "git", ["diff", "--cached", "--quiet"])? {
            if operation.phase == "conflict"
                && bridge_normalization == BridgeNormalization::Unchanged
            {
                // A conflict stopped StGit at the top patch it was pushing,
                // which owns the resolution.
                self.continue_stg(operation, &["refresh", "--index"])?;
            } else {
                // Otherwise the staged paths belong to the refreshed patch,
                // which is below the top once the bookkeeping is written.
                self.continue_stg(operation, &["refresh", "--patch", &patch.name, "--index"])?;
            }
        }
        let series = self.stg_series()?;
        let temporary = series
            .iter()
            .find(|name| name.starts_with("refresh-temp"))
            .cloned();
        if let Some(temporary) = temporary {
            self.continue_stg(
                operation,
                &[
                    "squash",
                    "--name",
                    &patch.name,
                    "--message",
                    &patch.message(),
                    &patch.name,
                    &temporary,
                ],
            )
            .map_err(|error| {
                error.context(
                    "refresh continuation stopped while squashing StGit's temporary patch; resolve and continue again",
                )
            })?;
        }
        if capture(&self.repo, "stg", ["series", "--unapplied", "--count"])? != "0" {
            self.continue_stg(operation, &["push", "--all"]).map_err(|error| {
                error.context(
                    "refresh continuation stopped while restoring applied patches; resolve and continue again",
                )
            })?;
        }
        if capture(&self.repo, "stg", ["top"])? != self.manifest()?.bookkeeping_patch {
            return Err(DomainError::operation_conflict(
                "patch refresh is incomplete; restore the bookkeeping patch before continuing",
                Some(operation),
            )
            .into());
        }
        let old_commit = operation
            .old_patches
            .iter()
            .find(|evidence| evidence.name == patch.name)
            .map(|evidence| evidence.commit.clone());
        self.finish_patch_refresh(operation, patch, capture_source, captured_paths, old_commit)
    }

    fn finish_patch_refresh(
        &mut self,
        operation: &OperationState,
        patch: Patch,
        capture: CaptureSource,
        captured_paths: Vec<String>,
        old_commit: Option<String>,
    ) -> Result<CommandResult> {
        if self.manifest()?.patch(&patch.name).is_none() {
            let index = self.manifest()?.insertion_index(&patch);
            self.edit_manifest([ManifestEdit::InsertPatch {
                index,
                patch: patch.clone(),
            }])?;
        }
        let generated = self.write_generated()?;
        self.refresh_bookkeeping(&generated)?;
        let new_commit = self.patch_commit(&patch.name)?;
        self.write_active(&ActivePatchState::Existing {
            patch: patch.name.clone(),
        })?;
        let check = self.check_written_operation(
            operation,
            ActivePatchRule::Allow,
            "checking",
            "mise run fork operation continue",
        )?;
        self.complete_local_operation(operation)?;
        Ok(CommandResult::PatchRefresh(PatchRefreshResult {
            patch: patch.name,
            capture,
            captured_paths,
            old_commit,
            new_commit,
            generated_paths: display_paths(&self.repo, &generated),
            check,
        }))
    }

    pub(crate) fn patch_finish(
        &self,
        target: &PatchTarget,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        let active = self.require_active_patch()?;
        let name = target
            .patch
            .clone()
            .unwrap_or_else(|| active.name().to_owned());
        if active.name() != name {
            return Err(DomainError::invalid_request(format!(
                "requested patch {name} is not active"
            ))
            .into());
        }
        self.require_no_operation()?;
        if !matches!(active, ActivePatchState::Existing { patch: _ }) {
            return Err(DomainError::invalid_request("draft patch has not been refreshed").into());
        }
        self.require_clean()?;
        let check = self.check_repository(ActivePatchRule::Allow)?;
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "patch.finish".into(),
                reads: vec![self.active_path()?.display().to_string()],
                writes: vec![self.active_path()?.display().to_string()],
                hooks: Vec::new(),
                ref_updates: Vec::new(),
                paths: Vec::new(),
                requires_confirmation: false,
            }));
        }
        self.clear_active()?;
        Ok(CommandResult::PatchFinish(PatchFinishResult {
            patch: name,
            check,
        }))
    }

    pub(crate) fn patch_remove(
        &mut self,
        args: PatchTransitionArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        self.patch_deactivate(args, mode, PatchDeactivation::Remove)
    }

    pub(crate) fn patch_disable(
        &mut self,
        args: PatchTransitionArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        self.patch_deactivate(args, mode, PatchDeactivation::Disable)
    }

    fn patch_deactivate(
        &mut self,
        args: PatchTransitionArgs,
        mode: ExecutionMode,
        deactivation: PatchDeactivation,
    ) -> Result<CommandResult> {
        self.require_clean()?;
        self.require_declared_branch()?;
        self.require_no_active_patch()?;
        self.require_no_operation()?;
        self.check_repository(ActivePatchRule::Forbid)?;
        if args.reason.is_blank() {
            return Err(DomainError::invalid_request("transition reason is required").into());
        }
        let available = self.manifest()?.patch_names();
        let (position, patch) = self
            .manifest()?
            .patches
            .iter()
            .enumerate()
            .find_map(|(index, patch)| (patch.name == args.patch).then(|| (index, patch.clone())))
            .ok_or_else(|| DomainError::patch_not_found(&args.patch, available, None))?;
        if patch.name == self.manifest()?.bookkeeping_patch {
            return Err(DomainError::invalid_request(
                "bookkeeping patch cannot be removed or disabled",
            )
            .into());
        }
        let commit = self.patch_commit(&patch.name)?;
        let command = deactivation.command_name();
        let plan = MutationPlan {
            command: command.into(),
            reads: vec![self.manifest_path.display().to_string(), commit.clone()],
            writes: vec![
                "StGit series".into(),
                "manifest/history".into(),
                "generated evidence".into(),
            ],
            hooks: Vec::new(),
            ref_updates: vec!["annotated recovery tag".into()],
            paths: patch.scope.clone(),
            requires_confirmation: false,
        };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(plan));
        }
        let mut operation = self.create_operation(deactivation.journal_command(), None)?;
        operation.phase = "removing".into();
        operation.intent = Some(OperationIntent::Transition {
            patch: patch.clone(),
            commit: commit.clone(),
            position,
            reason: args.reason.clone(),
        });
        self.write_operation(&operation)?;
        if let Err(error) = run(&self.repo, "stg", ["delete", &patch.name]) {
            operation.phase = "conflict".into();
            operation.next_actions = vec![
                "resolve conflicts".into(),
                "stg refresh".into(),
                "stg push --all".into(),
                "forkctl operation continue".into(),
            ];
            self.write_operation(&operation)?;
            return Err(error.context(format!(
                "{command} stopped; recovery tag {}",
                operation.recovery.tag
            )));
        }
        self.finish_patch_deactivate(
            &mut operation,
            patch,
            commit,
            position,
            args.reason,
            deactivation,
        )
    }

    fn finish_patch_deactivate(
        &mut self,
        operation: &mut OperationState,
        patch: Patch,
        commit: String,
        position: usize,
        reason: String,
        deactivation: PatchDeactivation,
    ) -> Result<CommandResult> {
        let record = DisabledPatch {
            patch: patch.clone(),
            commit: commit.clone(),
            position,
            reason,
            recovery: operation.recovery.clone(),
        };
        let recorded = match deactivation {
            PatchDeactivation::Disable => ManifestEdit::PushDisabled(record),
            PatchDeactivation::Remove => {
                ManifestEdit::PushHistory(HistoryEvent::PatchRemoved { record })
            }
        };
        self.edit_manifest([
            ManifestEdit::RemovePatch {
                name: patch.name.clone(),
            },
            recorded,
        ])?;
        self.finish_patch_transition(operation, patch.name, commit, deactivation.transition())
    }

    pub(crate) fn patch_enable(
        &mut self,
        name: &str,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        self.require_clean()?;
        self.require_declared_branch()?;
        self.require_no_active_patch()?;
        self.require_no_operation()?;
        self.check_repository(ActivePatchRule::Forbid)?;
        let record = self
            .manifest()?
            .disabled_patches
            .iter()
            .find(|record| record.patch.name == name)
            .cloned()
            .ok_or_else(|| {
                DomainError::invalid_request(format!("disabled patch not found: {name}"))
            })?;
        let plan = MutationPlan {
            command: "patch.enable".into(),
            reads: vec![record.commit.clone(), record.recovery.tag.clone()],
            writes: vec![
                "StGit series".into(),
                "manifest/history".into(),
                "generated evidence".into(),
            ],
            hooks: vec!["commit-msg via stg import".into()],
            ref_updates: vec!["annotated recovery tag".into()],
            paths: record.patch.scope.clone(),
            requires_confirmation: false,
        };
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(plan));
        }
        let mut operation = self.create_operation(JournalCommand::PatchEnable, None)?;
        operation.phase = "enabling".into();
        operation.intent = Some(OperationIntent::Transition {
            patch: record.patch.clone(),
            commit: record.commit.clone(),
            position: record.position,
            reason: record.reason.clone(),
        });
        self.write_operation(&operation)?;
        if let Err(error) = self.apply_disabled_patch(&record) {
            operation.phase = "conflict".into();
            operation.next_actions = vec![
                "resolve conflicts".into(),
                "stg add --update".into(),
                "stg refresh".into(),
                "stg push --all".into(),
                "forkctl operation continue".into(),
            ];
            self.write_operation(&operation)?;
            return Err(error.context(format!(
                "patch enable stopped; recovery tag {}",
                operation.recovery.tag
            )));
        }
        let index = record
            .position
            .min(self.manifest()?.patches.len().saturating_sub(1));
        self.edit_manifest([
            ManifestEdit::RemoveDisabled {
                name: name.to_owned(),
            },
            ManifestEdit::InsertPatch {
                index,
                patch: record.patch.clone(),
            },
            ManifestEdit::PushHistory(HistoryEvent::PatchEnabled {
                record: record.clone(),
                recovery: operation.recovery.clone(),
            }),
        ])?;
        self.finish_patch_transition(
            &mut operation,
            name.to_owned(),
            record.commit,
            PatchTransition::Enable,
        )
    }

    fn apply_disabled_patch(&self, record: &DisabledPatch) -> Result<()> {
        let active = self.manifest()?.patch_names();
        let insertion = record.position.min(active.len().saturating_sub(1));
        insertion
            .checked_sub(1)
            .and_then(|index| active.get(index))
            .map_or_else(
                || run(&self.repo, "stg", ["pop", "--all"]),
                |previous| run(&self.repo, "stg", ["goto", previous]),
            )?;
        let patch = capture(
            &self.repo,
            "git",
            ["format-patch", "--stdout", "-1", &record.commit],
        )?;
        let mut file = NamedTempFile::new_in(&self.repo)
            .internal(format!("create patch file in {}", self.repo.display()))?;
        file.write_all(patch.as_bytes())
            .internal("write temporary patch file")?;
        file.flush().internal("flush temporary patch file")?;
        run(
            &self.repo,
            "stg",
            [
                OsString::from("import"),
                OsString::from("--3way"),
                OsString::from("--name"),
                OsString::from(&record.patch.name),
                file.path().as_os_str().to_owned(),
            ],
        )?;
        run(&self.repo, "stg", ["push", "--all"])
    }

    pub(super) fn continue_patch_transition(
        &mut self,
        mut operation: OperationState,
        transition: PatchTransition,
        patch: Patch,
        commit: String,
        position: usize,
        reason: String,
    ) -> Result<CommandResult> {
        let conflicts = capture(
            &self.repo,
            "git",
            ["diff", "--name-only", "--diff-filter=U"],
        )?;
        if !conflicts.is_empty() {
            return Err(DomainError::operation_conflict(
                format!(
                    "unresolved paths remain: {}",
                    conflicts.lines().collect::<Vec<_>>().join(", ")
                ),
                Some(&operation),
            )
            .into());
        }
        if capture(&self.repo, "stg", ["series", "--unapplied", "--count"])? != "0" {
            run(&self.repo, "stg", ["push", "--all"])?;
        }
        let deactivation = match transition {
            PatchTransition::Enable => {
                let record = self
                    .manifest()?
                    .disabled_patches
                    .iter()
                    .find(|record| record.patch.name == patch.name)
                    .cloned()
                    .ok_or_else(|| {
                        DomainError::invalid_request(format!(
                            "disabled patch not found: {}",
                            patch.name
                        ))
                    })?;
                let index = position.min(self.manifest()?.patches.len().saturating_sub(1));
                self.edit_manifest([
                    ManifestEdit::RemoveDisabled {
                        name: patch.name.clone(),
                    },
                    ManifestEdit::InsertPatch {
                        index,
                        patch: patch.clone(),
                    },
                    ManifestEdit::PushHistory(HistoryEvent::PatchEnabled {
                        record,
                        recovery: operation.recovery.clone(),
                    }),
                ])?;
                return self.finish_patch_transition(
                    &mut operation,
                    patch.name,
                    commit,
                    PatchTransition::Enable,
                );
            }
            PatchTransition::Disable => PatchDeactivation::Disable,
            PatchTransition::Remove => PatchDeactivation::Remove,
        };
        self.finish_patch_deactivate(
            &mut operation,
            patch,
            commit,
            position,
            reason,
            deactivation,
        )
    }

    fn finish_patch_transition(
        &mut self,
        operation: &mut OperationState,
        patch: String,
        commit: String,
        transition: PatchTransition,
    ) -> Result<CommandResult> {
        let generated = self.write_generated()?;
        self.refresh_bookkeeping(&generated)?;
        let new_tip = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        operation.phase = "ready_to_publish".into();
        operation.new_tip = Some(new_tip.clone());
        operation.next_actions = vec!["forkctl publish".into()];
        self.write_operation(operation)?;
        let check = self.check_written_operation(
            operation,
            ActivePatchRule::Forbid,
            "ready_to_publish",
            "mise run fork publish, which checks again",
        )?;
        Ok(transition.into_result(PatchTransitionResult {
            patch,
            commit,
            recovery_tag: operation.recovery.tag.clone(),
            new_tip,
            check,
        }))
    }

    fn capture_paths(&self, patch: &Patch, source: &CaptureSource) -> Result<Vec<String>> {
        let inventory = self.worktree_inventory()?;
        let candidates = match source {
            CaptureSource::Staged => inventory.staged,
            CaptureSource::All => {
                let mut paths = inventory.staged;
                paths.extend(inventory.unstaged);
                paths.extend(inventory.untracked);
                paths
            }
            CaptureSource::Paths { pathspecs } => {
                if pathspecs.is_empty() {
                    return Err(
                        DomainError::invalid_request("at least one pathspec is required").into(),
                    );
                }
                let mut command = vec![
                    "ls-files",
                    "--modified",
                    "--others",
                    "--exclude-standard",
                    "--",
                ];
                command.extend(pathspecs.iter().map(String::as_str));
                capture(&self.repo, "git", command)?
                    .lines()
                    .map(str::to_owned)
                    .collect()
            }
        };
        let mut paths = candidates;
        paths.sort();
        paths.dedup();
        let rejected = paths
            .iter()
            .filter(|path| !patch.owns(path))
            .cloned()
            .collect::<Vec<_>>();
        if !rejected.is_empty() {
            return Err(DomainError::staged_scope_violation(patch.name.clone(), rejected).into());
        }
        Ok(paths)
    }

    fn stage_capture(&self, paths: &[String], source: &CaptureSource) -> Result<()> {
        if matches!(source, CaptureSource::Staged) {
            return Ok(());
        }
        let mut command = vec![OsString::from("add"), OsString::from("--")];
        command.extend(paths.iter().map(OsString::from));
        run(&self.repo, "git", command)
    }
}

fn apply_check_edit(patch: &mut Patch, edit: CheckEdit) {
    match edit {
        CheckEdit::Set { checks } => patch.checks = checks,
        CheckEdit::Add { checks } => {
            for check in checks {
                if let Some(existing) = patch
                    .checks
                    .iter_mut()
                    .find(|existing| existing.name == check.name)
                {
                    *existing = check;
                } else {
                    patch.checks.push(check);
                }
            }
        }
    }
}
