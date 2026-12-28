use std::iter;

use super::{App, check::ActivePatchRule};
use crate::{
    error::{AppResult as Result, DomainError},
    process::{capture, run},
    protocol::{
        CommandResult, ExecutionMode, MutationPlan, OperationAbortArgs, OperationAbortResult,
        OperationContinueResult, OperationStatusResult, PatchTransitionResult,
    },
    state::{JournalCommand, OperationIntent, OperationState},
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum BridgeNormalization {
    Unchanged,
    Normalized,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum PatchDeactivation {
    Remove,
    Disable,
}

impl PatchDeactivation {
    pub(super) fn command_name(self) -> &'static str {
        match self {
            Self::Remove => "patch.remove",
            Self::Disable => "patch.disable",
        }
    }

    pub(super) fn journal_command(self) -> JournalCommand {
        match self {
            Self::Remove => JournalCommand::PatchRemove,
            Self::Disable => JournalCommand::PatchDisable,
        }
    }

    pub(super) fn transition(self) -> PatchTransition {
        match self {
            Self::Remove => PatchTransition::Remove,
            Self::Disable => PatchTransition::Disable,
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum PatchTransition {
    Remove,
    Disable,
    Enable,
}

impl PatchTransition {
    pub(super) fn into_result(self, result: PatchTransitionResult) -> CommandResult {
        match self {
            Self::Remove => CommandResult::PatchRemove(result),
            Self::Disable => CommandResult::PatchDisable(result),
            Self::Enable => CommandResult::PatchEnable(result),
        }
    }
}

impl App {
    pub(crate) fn operation_status(&self) -> Result<OperationStatusResult> {
        Ok(OperationStatusResult {
            operation: self.read_operation()?,
        })
    }

    pub(crate) fn operation_continue(&mut self, mode: ExecutionMode) -> Result<CommandResult> {
        let operation = self.require_operation()?;
        self.load_operation_manifest()?;
        self.clear_restored_workspace_bootstrap()?;
        if mode == ExecutionMode::Plan {
            return Ok(CommandResult::Plan(MutationPlan {
                command: "operation.continue".into(),
                reads: vec![self.operation_path()?.display().to_string()],
                writes: vec![format!(
                    "continue {:?} from {}",
                    operation.command, operation.phase
                )],
                hooks: Vec::new(),
                ref_updates: Vec::new(),
                paths: Vec::new(),
                requires_confirmation: false,
            }));
        }
        let bridge_normalization = if self.normalize_append_bridge_head()?.is_some() {
            BridgeNormalization::Normalized
        } else {
            BridgeNormalization::Unchanged
        };
        let result = match operation.command {
            JournalCommand::Rebase => Some(Box::new(CommandResult::Rebase(Box::new(
                self.continue_rebase(operation)?,
            )))),
            JournalCommand::PatchEdit => {
                let Some(OperationIntent::Edit { patch }) = operation.intent.clone() else {
                    return Err(DomainError::operation_conflict(
                        "patch edit operation has no typed intent",
                        Some(&operation),
                    )
                    .into());
                };
                Some(Box::new(self.continue_patch_edit(&operation, patch)?))
            }
            JournalCommand::PatchRefresh => {
                let Some(OperationIntent::Refresh {
                    patch,
                    capture,
                    captured_paths,
                }) = operation.intent.clone()
                else {
                    return Err(DomainError::operation_conflict(
                        "patch refresh operation has no typed intent",
                        Some(&operation),
                    )
                    .into());
                };
                Some(Box::new(self.continue_patch_refresh(
                    &operation,
                    patch,
                    capture,
                    captured_paths,
                    bridge_normalization,
                )?))
            }
            JournalCommand::PatchRemove => Some(Box::new(
                self.continue_transition(operation, PatchTransition::Remove)?,
            )),
            JournalCommand::PatchDisable => Some(Box::new(
                self.continue_transition(operation, PatchTransition::Disable)?,
            )),
            JournalCommand::PatchEnable => Some(Box::new(
                self.continue_transition(operation, PatchTransition::Enable)?,
            )),
        };
        Ok(CommandResult::OperationContinue(Box::new(
            OperationContinueResult {
                operation: self.read_operation()?,
                result,
            },
        )))
    }

    fn continue_transition(
        &mut self,
        operation: OperationState,
        transition: PatchTransition,
    ) -> Result<CommandResult> {
        let Some(OperationIntent::Transition(intent)) = operation.intent.clone() else {
            return Err(DomainError::operation_conflict(
                "patch transition operation has no typed intent",
                Some(&operation),
            )
            .into());
        };
        let record = intent.into_disabled_patch(operation.recovery.clone());
        self.continue_patch_transition(operation, transition, record)
    }

    pub(crate) fn operation_abort(
        &mut self,
        args: &OperationAbortArgs,
        mode: ExecutionMode,
    ) -> Result<CommandResult> {
        let operation = self.require_operation()?;
        self.load_operation_manifest()?;
        let restored_tip = self
            .append_bridge_stack_tip(&operation.old_tip)?
            .unwrap_or_else(|| operation.old_tip.clone());
        let plan = MutationPlan {
            command: "operation.abort".into(),
            reads: vec![self.operation_path()?.display().to_string()],
            writes: vec![
                format!("restore HEAD to {restored_tip}"),
                "restore StGit operation state".into(),
                "restore tracked manifest from recovered stack".into(),
            ],
            hooks: Vec::new(),
            ref_updates: vec![format!("HEAD -> {restored_tip}")],
            paths: self.dirty_paths()?,
            requires_confirmation: true,
        };
        match mode {
            ExecutionMode::Plan => Ok(CommandResult::Plan(plan)),
            ExecutionMode::Execute if !args.confirmed => {
                Err(DomainError::invalid_request("operation abort requires --yes").into())
            }
            ExecutionMode::Execute => self.execute_operation_abort(operation, restored_tip),
        }
    }

    fn execute_operation_abort(
        &mut self,
        operation: OperationState,
        restored_tip: String,
    ) -> Result<CommandResult> {
        if operation.command == JournalCommand::Rebase {
            self.require_no_active_patch()?;
        }
        if let Some(stack_tip) = self.normalize_append_bridge_head()? {
            run(&self.repo, "git", ["reset", "--hard", &stack_tip])?;
        }
        self.clear_restored_workspace_bootstrap()?;
        self.restore_operation_stack(&operation, &restored_tip)?;
        self.verify_restored_operation_stack(&operation, &restored_tip)?;
        self.manifest = None;
        self.manifest_error = None;
        let rediscovered = Self::discover(
            self.manifest_path
                .strip_prefix(&self.repo)
                .unwrap_or(&self.manifest_path),
        )?;
        self.manifest = rediscovered.manifest;
        self.manifest_error = rediscovered.manifest_error;
        self.manifest_text = rediscovered.manifest_text;
        self.manifest_edits.clear();
        // The restored stack is verified commit by commit above, so the
        // operation ends here. The check then reports on the state the
        // operation started from, which it may never have passed.
        self.complete_local_operation(&operation)?;
        let active_patch = match operation.command {
            JournalCommand::PatchRefresh
            | JournalCommand::PatchEdit
            | JournalCommand::PatchRemove
            | JournalCommand::PatchDisable
            | JournalCommand::PatchEnable => ActivePatchRule::Allow,
            JournalCommand::Rebase => ActivePatchRule::Forbid,
        };
        let check = self
            .check_restored_repository(active_patch)
            .map_err(|error| {
                error.context(format!(
                    "operation {} was aborted and HEAD restored to {restored_tip}, but the restored stack fails check",
                    operation.id
                ))
            })?;
        Ok(CommandResult::OperationAbort(OperationAbortResult {
            operation_id: operation.id,
            restored_tip,
            check,
        }))
    }

    fn restore_operation_stack(
        &self,
        operation: &OperationState,
        restored_tip: &str,
    ) -> Result<()> {
        if !capture(
            &self.repo,
            "git",
            ["diff", "--name-only", "--diff-filter=U"],
        )?
        .is_empty()
        {
            run(&self.repo, "stg", ["undo", "--hard"])?;
        }
        // Discard the tracked changes the plan lists, such as a lockfile a hook
        // rewrote; StGit refuses to delete patches over them.
        run(&self.repo, "git", ["reset", "--hard", "HEAD"])?;
        run(&self.repo, "stg", ["delete", "--all", "--conflicts=allow"])?;
        run(&self.repo, "git", ["reset", "--hard", restored_tip])?;
        // Name every patch, newest first: unnamed, StGit cuts names from
        // commit subjects to `stgit.namelength` characters.
        let command = iter::once("uncommit".to_owned())
            .chain(
                operation
                    .old_patches
                    .iter()
                    .rev()
                    .map(|patch| patch.name.clone()),
            )
            .collect::<Vec<_>>();
        run(&self.repo, "stg", command)
    }

    fn verify_restored_operation_stack(
        &self,
        operation: &OperationState,
        restored_tip: &str,
    ) -> Result<()> {
        let actual_tip = capture(&self.repo, "git", ["rev-parse", "HEAD"])?;
        ensure_operation_eq(operation, actual_tip.as_str(), restored_tip, || {
            format!("abort restored HEAD to {actual_tip}, expected {restored_tip}")
        })?;
        let actual_base = capture(&self.repo, "stg", ["id", "{base}"])?;
        ensure_operation_eq(operation, &actual_base, &operation.old_base, || {
            format!(
                "abort restored StGit base to {actual_base}, expected {}",
                operation.old_base
            )
        })?;
        let expected = operation
            .old_patches
            .iter()
            .map(|patch| patch.name.clone())
            .collect::<Vec<_>>();
        let actual = self.stg_series()?;
        ensure_operation_eq(operation, &actual, &expected, || {
            format!(
                "abort restored patch order {}, expected {}",
                actual.join(", "),
                expected.join(", ")
            )
        })?;
        for evidence in &operation.old_patches {
            let actual = self.patch_commit(&evidence.name)?;
            ensure_operation_eq(operation, &actual, &evidence.commit, || {
                format!(
                    "abort restored patch {} to {actual}, expected {}",
                    evidence.name, evidence.commit
                )
            })?;
        }
        Ok(())
    }
}

pub(super) fn ensure_operation_eq<T: PartialEq + ?Sized>(
    operation: &OperationState,
    actual: &T,
    expected: &T,
    message: impl FnOnce() -> String,
) -> Result<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(DomainError::operation_conflict(message(), Some(operation)).into())
    }
}
