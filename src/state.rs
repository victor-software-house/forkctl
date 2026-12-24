use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::manifest::{BaseTarget, Patch, RecoveryEvidence};
use crate::protocol::CaptureSource;

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum ActivePatchState {
    Draft { metadata: Patch },
    Existing { patch: String },
}

impl ActivePatchState {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Draft { metadata } => &metadata.name,
            Self::Existing { patch } => patch,
        }
    }
}

/// The command that started an operation, as its journal records it.
#[derive(Debug, Clone, Copy, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JournalCommand {
    PatchRefresh,
    PatchEdit,
    PatchRemove,
    PatchDisable,
    PatchEnable,
    Rebase,
}

impl JournalCommand {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::PatchRefresh => "patch_refresh",
            Self::PatchEdit => "patch_edit",
            Self::PatchRemove => "patch_remove",
            Self::PatchDisable => "patch_disable",
            Self::PatchEnable => "patch_enable",
            Self::Rebase => "rebase",
        }
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchCommitEvidence {
    pub name: String,
    pub commit: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReportEvidence {
    pub path: String,
    pub object_id: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum OperationIntent {
    Edit {
        patch: Patch,
    },
    Refresh {
        patch: Patch,
        capture: CaptureSource,
        captured_paths: Vec<String>,
    },
    Transition {
        patch: Patch,
        commit: String,
        position: usize,
        reason: String,
    },
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OperationState {
    pub schema: u32,
    pub id: String,
    pub command: JournalCommand,
    pub phase: String,
    pub started_at_unix_ms: u128,
    pub expected_remote_sha: String,
    pub old_base: String,
    pub old_tip: String,
    pub old_patches: Vec<PatchCommitEvidence>,
    pub recovery: RecoveryEvidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication_recovery: Option<RecoveryEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<OperationIntent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<BaseTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_tip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<ReportEvidence>,
    #[serde(default)]
    pub next_actions: Vec<String>,
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::JournalCommand;

    #[rstest]
    #[case(JournalCommand::PatchRefresh)]
    #[case(JournalCommand::PatchEdit)]
    #[case(JournalCommand::PatchRemove)]
    #[case(JournalCommand::PatchDisable)]
    #[case(JournalCommand::PatchEnable)]
    #[case(JournalCommand::Rebase)]
    fn journal_command_as_str_matches_serde_name(#[case] command: JournalCommand) {
        assert_eq!(serde_json::to_value(command).unwrap(), command.as_str());
    }
}
