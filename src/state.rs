use bok::EnumStr;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    manifest::{BaseTarget, DisabledPatch, Patch, RecoveryEvidence},
    protocol::CaptureSource,
};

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
#[derive(Debug, Clone, Copy, Deserialize, EnumStr, Eq, JsonSchema, PartialEq, Serialize)]
#[bok(rename_all = "snake_case", copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JournalCommand {
    PatchRefresh,
    PatchEdit,
    PatchRemove,
    PatchDisable,
    PatchEnable,
    Rebase,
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
#[serde(untagged, deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum TransitionIntent {
    Record {
        record: DisabledPatch,
    },
    Legacy {
        patch: Patch,
        commit: String,
        position: usize,
        reason: String,
    },
}

impl TransitionIntent {
    pub(crate) fn into_disabled_patch(self, recovery: RecoveryEvidence) -> DisabledPatch {
        match self {
            Self::Record { record } => record,
            Self::Legacy {
                patch,
                commit,
                position,
                reason,
            } => DisabledPatch::from_legacy_transition(patch, commit, position, reason, recovery),
        }
    }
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
    Transition(TransitionIntent),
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
mod tests;
