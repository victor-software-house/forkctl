mod args;
mod schema;
mod views;

pub(crate) use args::{
    CheckArgs, CheckScope, ContractEditArgs, EmptyArgs, InitArgs, OperationAbortArgs,
    PatchEditArgs, PatchName, PatchRefreshArgs, PatchTarget, PatchTransitionArgs, PublishArgs,
    RebaseArgs,
};
use bok::EnumStr;
pub(crate) use schema::{SchemaDocument, schema_document};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub(crate) use views::{
    BaseStatus, DownstreamStatus, OperationErrorDetails, RebaseRecovery, UpstreamStatus,
};

use crate::{
    manifest::{BaseTarget, Check, Contracts, Patch, PatchLayer, PublishMode},
    state::{ActivePatchState, OperationState},
};

pub(crate) const PROTOCOL_VERSION: u32 = 3;

#[derive(Debug, Clone, Copy, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ExecutionMode {
    Execute,
    Plan,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApiInvocation {
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    pub mode: ExecutionMode,
    pub request: ApiRequest,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "command", content = "arguments", deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum ApiRequest {
    #[serde(rename = "init")]
    Init(InitArgs),
    #[serde(rename = "status")]
    Status(EmptyArgs),
    #[serde(rename = "check")]
    Check(CheckArgs),
    #[serde(rename = "patch.list")]
    PatchList(EmptyArgs),
    #[serde(rename = "patch.show")]
    PatchShow(PatchTarget),
    #[serde(rename = "patch.create")]
    PatchCreate(Patch),
    #[serde(rename = "patch.select")]
    PatchSelect(PatchName),
    #[serde(rename = "patch.edit")]
    PatchEdit(PatchEditArgs),
    #[serde(rename = "patch.refresh")]
    PatchRefresh(PatchRefreshArgs),
    #[serde(rename = "patch.finish")]
    PatchFinish(PatchTarget),
    #[serde(rename = "patch.remove")]
    PatchRemove(PatchTransitionArgs),
    #[serde(rename = "patch.disable")]
    PatchDisable(PatchTransitionArgs),
    #[serde(rename = "patch.enable")]
    PatchEnable(PatchName),
    #[serde(rename = "contract.edit")]
    ContractEdit(ContractEditArgs),
    #[serde(rename = "upgrade")]
    Upgrade(EmptyArgs),
    #[serde(rename = "rebase")]
    Rebase(RebaseArgs),
    #[serde(rename = "publish")]
    Publish(PublishArgs),
    #[serde(rename = "operation.status")]
    OperationStatus(EmptyArgs),
    #[serde(rename = "operation.continue")]
    OperationContinue(EmptyArgs),
    #[serde(rename = "operation.abort")]
    OperationAbort(OperationAbortArgs),
}

impl ApiRequest {
    pub(crate) fn command(&self) -> &'static str {
        match self {
            Self::Init(_) => "init",
            Self::Status(_) => "status",
            Self::Check(_) => "check",
            Self::PatchList(_) => "patch.list",
            Self::PatchShow(_) => "patch.show",
            Self::PatchCreate(_) => "patch.create",
            Self::PatchSelect(_) => "patch.select",
            Self::PatchEdit(_) => "patch.edit",
            Self::PatchRefresh(_) => "patch.refresh",
            Self::PatchFinish(_) => "patch.finish",
            Self::PatchRemove(_) => "patch.remove",
            Self::PatchDisable(_) => "patch.disable",
            Self::PatchEnable(_) => "patch.enable",
            Self::ContractEdit(_) => "contract.edit",
            Self::Upgrade(_) => "upgrade",
            Self::Rebase(_) => "rebase",
            Self::Publish(_) => "publish",
            Self::OperationStatus(_) => "operation.status",
            Self::OperationContinue(_) => "operation.continue",
            Self::OperationAbort(_) => "operation.abort",
        }
    }

    pub(crate) fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::Status(_)
                | Self::Check(_)
                | Self::PatchList(_)
                | Self::PatchShow(_)
                | Self::OperationStatus(_)
        )
    }
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum ScopeEdit {
    Set {
        patterns: Vec<String>,
    },
    AddRemove {
        add: Vec<String>,
        remove: Vec<String>,
    },
}

/// Replacement or additive edit of a patch's declared checks.
#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum CheckEdit {
    Set { checks: Vec<Check> },
    Add { checks: Vec<Check> },
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum CaptureSource {
    Staged,
    All,
    Paths { pathspecs: Vec<String> },
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum ApiResponse {
    Success {
        protocol_version: u32,
        command: String,
        mode: ExecutionMode,
        #[serde(flatten)]
        outcome: Box<Outcome>,
    },
    Error {
        protocol_version: u32,
        command: String,
        mode: ExecutionMode,
        error: ApiError,
    },
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum CommandResult {
    Init(InitResult),
    Status(Box<StatusResult>),
    Check(CheckResult),
    PatchList(PatchListResult),
    PatchShow(PatchShowResult),
    PatchCreate(PatchCreateResult),
    PatchSelect(PatchSelectResult),
    PatchEdit(PatchEditResult),
    PatchRefresh(PatchRefreshResult),
    PatchFinish(PatchFinishResult),
    PatchRemove(PatchTransitionResult),
    PatchDisable(PatchTransitionResult),
    PatchEnable(PatchTransitionResult),
    ContractEdit(ContractEditResult),
    Upgrade(UpgradeResult),
    Rebase(Box<RebaseResult>),
    Publish(PublishResult),
    OperationStatus(Box<OperationStatusResult>),
    OperationContinue(Box<OperationContinueResult>),
    OperationAbort(OperationAbortResult),
    Plan(MutationPlan),
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct Outcome {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    pub result: CommandResult,
    pub notices: Vec<Notice>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct Notice {
    pub code: NoticeCode,
    pub message: String,
    pub details: NoticeDetails,
}

#[derive(Debug, Clone, Copy, JsonSchema, Serialize)]
#[serde(rename_all = "snake_case")]
#[expect(
    dead_code,
    reason = "protocol schema variants serialized for downstream consumers"
)]
pub(crate) enum NoticeCode {
    UpstreamPatchDropped,
    ActivePatchRetained,
    HookModifiedIndex,
    NoChangesCaptured,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[expect(
    dead_code,
    reason = "protocol schema variants serialized for downstream consumers"
)]
pub(crate) enum NoticeDetails {
    None,
    Patch {
        patch: String,
    },
    Paths {
        paths: Vec<String>,
    },
    Dropped {
        patch: String,
        commit: String,
        recovery_tag: String,
    },
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct ApiError {
    pub code: ApiErrorCode,
    pub message: String,
    pub causes: Vec<String>,
    pub details: ErrorDetails,
    pub retryable: bool,
    pub suggested_command: Option<String>,
}

#[derive(Debug, Clone, Copy, EnumStr, JsonSchema, Serialize)]
#[bok(rename_all = "snake_case", copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ApiErrorCode {
    InvalidRequest,
    UnsupportedProtocol,
    RepositoryNotFound,
    ManifestInvalid,
    DirtyWorktree,
    ActivePatchRequired,
    ActivePatchExists,
    PatchNotFound,
    StagedScopeViolation,
    CaptureConflict,
    OperationInProgress,
    OperationConflict,
    CheckFailed,
    RemoteAdvanced,
    PublicationRejected,
    GithubAuthMissing,
    GithubApiFailed,
    SubprocessFailed,
    InternalError,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ErrorDetails {
    None,
    Paths {
        patch: Option<String>,
        paths: Vec<String>,
    },
    Patch {
        requested: Option<String>,
        available: Vec<String>,
        active: Option<String>,
    },
    Operation(Box<OperationErrorDetails>),
    Check {
        findings: Vec<CheckFinding>,
    },
    Remote {
        remote: String,
        git_ref: String,
        expected: Option<String>,
        actual: Option<String>,
        stderr: String,
    },
    Subprocess {
        program: String,
        args: Vec<String>,
        cwd: String,
        exit_code: Option<i32>,
        stderr: String,
    },
    Request {
        field: Option<String>,
        issue: String,
    },
}

impl ErrorDetails {
    pub(crate) fn from_operation(operation: &OperationState) -> Self {
        Self::Operation(Box::new(OperationErrorDetails(operation.clone())))
    }
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct CheckFinding {
    pub code: String,
    pub subject: String,
    pub message: String,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct CheckResult {
    pub scope: CheckScope,
    pub ok: bool,
    pub patch: Option<String>,
    pub checked_paths: Vec<String>,
    pub rejected_paths: Vec<String>,
    pub findings: Vec<CheckFinding>,
    pub canonical_base: Option<String>,
    pub stack_base: Option<String>,
    pub patch_count: Option<usize>,
    pub declared_checks: Option<usize>,
    pub source_tree: Option<String>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct InitResult {
    pub created: bool,
    pub hydrated: bool,
    pub manifest: String,
    pub base_target: BaseTarget,
    pub bookkeeping_commit: String,
    pub check: CheckResult,
}

#[derive(Debug, Clone, Default, JsonSchema, Serialize)]
pub(crate) struct WorktreeInventory {
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct StatusResult {
    pub repository: String,
    pub manifest: String,
    pub current_branch: Option<String>,
    #[serde(flatten)]
    pub downstream: DownstreamStatus,
    pub downstream_sha: Option<String>,
    #[serde(flatten)]
    pub upstream: UpstreamStatus,
    #[serde(flatten)]
    pub base: BaseStatus,
    pub patches: Vec<PatchSummary>,
    pub active_patch: Option<ActivePatchState>,
    #[serde(flatten)]
    pub worktree: WorktreeInventory,
    pub operation: Option<OperationState>,
    pub check: CheckSummary,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct CheckSummary {
    pub ok: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchSummary {
    pub name: String,
    pub layer: PatchLayer,
    pub state: String,
    pub commit: Option<String>,
    pub active: bool,
}

impl PatchSummary {
    pub(crate) fn declared(
        name: String,
        layer: PatchLayer,
        state: &'static str,
        commit: Option<String>,
        active: Option<&ActivePatchState>,
    ) -> Self {
        let active = active.is_some_and(|value| value.name() == name);
        Self {
            name,
            layer,
            state: state.to_owned(),
            commit,
            active,
        }
    }

    pub(crate) fn disabled(name: String, layer: PatchLayer, commit: String) -> Self {
        Self {
            name,
            layer,
            state: "disabled".into(),
            commit: Some(commit),
            active: false,
        }
    }
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchListResult {
    pub patches: Vec<PatchSummary>,
    pub active_patch: Option<ActivePatchState>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchShowResult {
    pub patch: Patch,
    pub commit: Option<String>,
    pub changed_paths: Vec<String>,
    pub export: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchCreateResult {
    pub active_patch: ActivePatchState,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchSelectResult {
    pub previous: Option<ActivePatchState>,
    pub active_patch: ActivePatchState,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchEditResult {
    pub patch: Patch,
    pub old_commit: String,
    pub new_commit: String,
    pub generated_paths: Vec<String>,
    pub check: CheckResult,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchRefreshResult {
    pub patch: String,
    pub capture: CaptureSource,
    pub captured_paths: Vec<String>,
    pub old_commit: Option<String>,
    pub new_commit: String,
    pub generated_paths: Vec<String>,
    pub check: CheckResult,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchFinishResult {
    pub patch: String,
    pub check: CheckResult,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct PatchTransitionResult {
    pub patch: String,
    pub commit: String,
    pub recovery_tag: String,
    pub new_tip: String,
    pub check: CheckResult,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct ContractEditResult {
    pub contracts: Contracts,
    pub generated_paths: Vec<String>,
    pub check: CheckResult,
}

/// What `upgrade` changed. A manifest already at the current schema reports
/// equal schemas, no generated paths, and no check.
#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct UpgradeResult {
    pub from_schema: u32,
    pub to_schema: u32,
    pub generated_paths: Vec<String>,
    pub check: Option<CheckResult>,
}

#[derive(Debug, Clone, Default, JsonSchema, Serialize)]
pub(crate) struct MutationPlan {
    pub command: String,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    pub hooks: Vec<String>,
    pub ref_updates: Vec<String>,
    pub paths: Vec<String>,
    pub requires_confirmation: bool,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct RebaseResult {
    pub selected_target: String,
    #[serde(flatten)]
    pub recovery: RebaseRecovery,
    pub new_base: String,
    pub new_tip: String,
    pub report_path: String,
    pub report_object_id: String,
    pub dropped_patches: Vec<String>,
    pub path_changed_patches: Vec<String>,
    pub check: CheckResult,
}

#[derive(Debug, Clone, Default, JsonSchema, Serialize)]
pub(crate) struct PublishResult {
    pub branch: String,
    pub head: String,
    pub already_published: bool,
    pub fast_forward: bool,
    pub mode: PublishMode,
    pub recovery_tags: Vec<String>,
    pub pushed_refs: Vec<String>,
    pub expected_lease: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_url: Option<String>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct OperationStatusResult {
    pub operation: Option<OperationState>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct OperationContinueResult {
    pub operation: Option<OperationState>,
    pub result: Option<Box<CommandResult>>,
}

#[derive(Debug, Clone, JsonSchema, Serialize)]
pub(crate) struct OperationAbortResult {
    pub operation_id: String,
    pub restored_tip: String,
    pub check: CheckResult,
}

impl Outcome {
    pub(crate) fn new(result: CommandResult) -> Self {
        Self {
            operation_id: None,
            result,
            notices: Vec::new(),
        }
    }
}

impl ApiResponse {
    pub(crate) fn success(command: &str, mode: ExecutionMode, outcome: Outcome) -> Self {
        Self::Success {
            protocol_version: PROTOCOL_VERSION,
            command: command.to_owned(),
            mode,
            outcome: Box::new(outcome),
        }
    }

    pub(crate) fn error(command: &str, mode: ExecutionMode, error: ApiError) -> Self {
        Self::Error {
            protocol_version: PROTOCOL_VERSION,
            command: command.to_owned(),
            mode,
            error,
        }
    }
}
