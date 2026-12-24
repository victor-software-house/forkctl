use ctl_core::{
    Column, Document, Fields, Notice as UiNotice, NoticeLevel, Outcome, Present, Section, Table,
    Text,
};
use serde::{Serialize, Serializer};

use crate::protocol::{
    ApiError, ApiErrorCode, ApiResponse, CheckResult, CommandResult, ContractEditResult,
    ExecutionMode, MutationPlan, OperationStatusResult, PatchListResult, PatchRefreshResult,
    PatchSelectResult, PatchShowResult, PatchSummary, PatchTransitionResult, PublishResult,
    RebaseResult, StatusResult, UpgradeResult,
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum ErrorStream {
    /// Route error responses to stderr via `Outcome::Error`.
    Stderr,
    /// Keep JSON error responses on stdout as the single output document.
    Stdout,
}

pub(crate) enum Report {
    Response {
        response: Box<ApiResponse>,
        update_notice: Option<String>,
        error_stream: ErrorStream,
    },
    Json(serde_json::Value),
    Text(String),
}

impl Report {
    pub(crate) fn response(
        response: ApiResponse,
        update_notice: Option<String>,
        error_stream: ErrorStream,
    ) -> Self {
        Self::Response {
            response: Box::new(response),
            update_notice,
            error_stream,
        }
    }

    pub(crate) fn json(value: serde_json::Value) -> Self {
        Self::Json(value)
    }

    pub(crate) fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }
}

impl Serialize for Report {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Response {
                response,
                update_notice: _,
                error_stream: _,
            } => response.serialize(serializer),
            Self::Json(value) => value.serialize(serializer),
            Self::Text(value) => value.serialize(serializer),
        }
    }
}

impl Present for Report {
    fn present(&self) -> Document {
        match self {
            Self::Response {
                response,
                update_notice,
                error_stream: _,
            } => present_response(response, update_notice.as_deref()),
            Self::Json(value) => Document::new().verbatim(value.to_string()),
            Self::Text(value) => Document::new().verbatim(value.clone()),
        }
    }

    fn outcome(&self) -> Outcome {
        match self {
            Self::Response {
                response,
                update_notice: _,
                error_stream: ErrorStream::Stderr,
            } if matches!(
                response.as_ref(),
                ApiResponse::Error {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    error: _,
                }
            ) =>
            {
                Outcome::Error
            }
            Self::Response {
                response: _,
                update_notice: _,
                error_stream: _,
            }
            | Self::Json(_)
            | Self::Text(_) => Outcome::Success,
        }
    }

    fn exit_code(&self) -> u8 {
        match self {
            Self::Response {
                response,
                update_notice: _,
                error_stream: _,
            } if matches!(
                response.as_ref(),
                ApiResponse::Error {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    error: ApiError {
                        code: ApiErrorCode::InvalidRequest,
                        message: _,
                        causes: _,
                        details: _,
                        retryable: _,
                        suggested_command: _,
                    },
                }
            ) =>
            {
                2
            }
            Self::Response {
                response,
                update_notice: _,
                error_stream: _,
            } if matches!(
                response.as_ref(),
                ApiResponse::Error {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    error: _,
                }
            ) =>
            {
                Outcome::Error.default_exit_code()
            }
            Self::Response {
                response: _,
                update_notice: _,
                error_stream: _,
            }
            | Self::Json(_)
            | Self::Text(_) => Outcome::Success.default_exit_code(),
        }
    }
}

fn present_response(response: &ApiResponse, update_notice: Option<&str>) -> Document {
    match response {
        ApiResponse::Success {
            protocol_version: _,
            command,
            mode,
            operation_id: _,
            result,
            notices,
        } => {
            let mut document = Document::new().heading(format!("forkctl · {command}"));
            if *mode == ExecutionMode::Plan {
                document = document.notice(UiNotice::new(
                    NoticeLevel::Success,
                    "mutation plan ready; no state changed",
                ));
            }
            document = append_result(document, result);
            for notice in notices {
                document = document.notice(
                    UiNotice::new(NoticeLevel::Warning, notice.message.clone())
                        .code(format!("{:?}", notice.code)),
                );
            }
            if let Some(message) = update_notice {
                document = document.notice(UiNotice::new(NoticeLevel::Warning, message));
            }
            document
        }
        ApiResponse::Error {
            protocol_version: _,
            command,
            mode: _,
            error,
        } => present_error(command, error),
    }
}

fn append_result(document: Document, result: &CommandResult) -> Document {
    match result {
        CommandResult::Init(result) => document.fields(
            Fields::new()
                .row("created", result.created.to_string())
                .row("hydrated", result.hydrated.to_string())
                .row("manifest", result.manifest.clone())
                .row("base", result.base_target.commit.clone())
                .row("bookkeeping", result.bookkeeping_commit.clone()),
        ),
        CommandResult::Status(result) => append_status(document, result),
        CommandResult::Check(result) => append_check(document, result),
        CommandResult::PatchList(result) => append_patch_list(document, result),
        CommandResult::PatchShow(result) => append_patch_show(document, result),
        CommandResult::PatchCreate(result) => document
            .fields(Fields::new().row("active patch", result.active_patch.name().to_owned())),
        CommandResult::PatchSelect(result) => document.fields(patch_select_fields(result)),
        CommandResult::PatchEdit(result) => document.fields(
            Fields::new()
                .row("patch", result.patch.name.clone())
                .row("old commit", result.old_commit.clone())
                .row("new commit", result.new_commit.clone())
                .row("generated", display_list(&result.generated_paths)),
        ),
        CommandResult::PatchRefresh(result) => document.fields(patch_refresh_fields(result)),
        CommandResult::PatchFinish(result) => document.fields(
            Fields::new()
                .row("patch", result.patch.clone())
                .row("check", "passed"),
        ),
        CommandResult::PatchRemove(result)
        | CommandResult::PatchDisable(result)
        | CommandResult::PatchEnable(result) => document.fields(patch_transition_fields(result)),
        CommandResult::ContractEdit(result) => document.fields(contract_edit_fields(result)),
        CommandResult::Upgrade(result) => document.fields(upgrade_fields(result)),
        CommandResult::Rebase(result) => document.fields(rebase_fields(result)),
        CommandResult::Publish(result) => append_publish(document, result),
        CommandResult::OperationStatus(result) => append_operation(document, result),
        CommandResult::OperationContinue(result) => document.fields(
            Fields::new().row(
                "operation",
                result
                    .operation
                    .as_ref()
                    .map_or_else(|| "completed".into(), |value| value.id.clone()),
            ),
        ),
        CommandResult::OperationAbort(result) => document.fields(
            Fields::new()
                .row("operation", result.operation_id.clone())
                .row("restored tip", result.restored_tip.clone()),
        ),
        CommandResult::Plan(result) => document.fields(plan_fields(result)),
    }
}

fn patch_select_fields(result: &PatchSelectResult) -> Fields {
    Fields::new()
        .row(
            "previous",
            result
                .previous
                .as_ref()
                .map_or_else(|| "none".into(), |value| value.name().to_owned()),
        )
        .row("active patch", result.active_patch.name().to_owned())
}

fn patch_refresh_fields(result: &PatchRefreshResult) -> Fields {
    Fields::new()
        .row("patch", result.patch.clone())
        .row("captured", display_list(&result.captured_paths))
        .row(
            "old commit",
            result.old_commit.clone().unwrap_or_else(|| "draft".into()),
        )
        .row("new commit", result.new_commit.clone())
        .row("generated", display_list(&result.generated_paths))
}

fn patch_transition_fields(result: &PatchTransitionResult) -> Fields {
    Fields::new()
        .row("patch", result.patch.clone())
        .row("former commit", result.commit.clone())
        .row("new tip", result.new_tip.clone())
        .row("recovery", result.recovery_tag.clone())
        .row("check", "passed")
}

fn contract_edit_fields(result: &ContractEditResult) -> Fields {
    Fields::new()
        .row(
            "allowed base globs",
            result.contracts.allow_base.len().to_string(),
        )
        .row(
            "required text assertions",
            result.contracts.required_text.len().to_string(),
        )
        .row("check", "passed")
}

fn upgrade_fields(result: &UpgradeResult) -> Fields {
    let fields = Fields::new()
        .row("from schema", result.from_schema.to_string())
        .row("to schema", result.to_schema.to_string());
    if result.check.is_none() {
        return fields.row("manifest", "already current");
    }
    fields
        .row("generated", display_list(&result.generated_paths))
        .row("check", "passed")
}

fn rebase_fields(result: &RebaseResult) -> Fields {
    Fields::new()
        .row("target", result.selected_target.clone())
        .row("old tip", result.old_tip.clone())
        .row("new tip", result.new_tip.clone())
        .row("recovery", result.recovery_tag.clone())
        .row("report", result.report_path.clone())
        .row("dropped", display_list(&result.dropped_patches))
        .row("paths changed", display_list(&result.path_changed_patches))
}

fn plan_fields(result: &MutationPlan) -> Fields {
    Fields::new()
        .row("command", result.command.clone())
        .row("reads", display_list(&result.reads))
        .row("writes", display_list(&result.writes))
        .row("hooks", display_list(&result.hooks))
        .row("ref updates", display_list(&result.ref_updates))
        .row("paths", display_list(&result.paths))
        .row(
            "confirmation",
            if result.requires_confirmation { "required" } else { "not required" },
        )
}

fn append_publish(document: Document, result: &PublishResult) -> Document {
    document.fields(
        Fields::new()
            .row("branch", result.branch.clone())
            .row("head", result.head.clone())
            .row("mode", result.mode.to_string())
            .row(
                "publication",
                if result.already_published {
                    "already published".into()
                } else if result.proposal_branch.is_some() {
                    format!(
                        "proposal {}",
                        result
                            .proposal_url
                            .as_deref()
                            .unwrap_or_else(|| result.proposal_branch.as_deref().unwrap_or("open"))
                    )
                } else if result.fast_forward {
                    "fast-forward".into()
                } else {
                    "leased rewrite".into()
                },
            )
            .row(
                "recovery",
                if result.recovery_tags.is_empty() {
                    "not required".into()
                } else {
                    result.recovery_tags.join(", ")
                },
            )
            .row("lease", result.expected_lease.clone()),
    )
}

fn append_status(document: Document, result: &StatusResult) -> Document {
    let document = document.fields(
        Fields::new()
            .row("repository", result.repository.clone())
            .row("manifest", result.manifest.clone())
            .row(
                "branch",
                format!(
                    "{} (declared {})",
                    result.current_branch.as_deref().unwrap_or("detached"),
                    result.declared_branch
                ),
            )
            .row("publish", result.publish_mode.to_string())
            .row(
                "downstream",
                format!(
                    "{} {}",
                    result.downstream_remote,
                    result.downstream_sha.as_deref().unwrap_or("unavailable")
                ),
            )
            .row(
                "base",
                format!("{} {}", result.selected_target, result.stack_base),
            )
            .row(
                "active",
                result
                    .active_patch
                    .as_ref()
                    .map_or_else(|| "none".into(), |value| value.name().to_owned()),
            )
            .row("staged", display_list(&result.staged))
            .row("unstaged", display_list(&result.unstaged))
            .row("untracked", display_list(&result.untracked))
            .row(
                "check",
                if result.check.ok {
                    "passed".into()
                } else {
                    result
                        .check
                        .message
                        .clone()
                        .unwrap_or_else(|| "failed".into())
                },
            ),
    );
    let document = append_patch_rows(document, &result.patches);
    append_operation(
        document,
        &OperationStatusResult {
            operation: result.operation.clone(),
        },
    )
}

fn append_check(document: Document, result: &CheckResult) -> Document {
    document
        .notice(UiNotice::new(NoticeLevel::Success, "check passed"))
        .fields(
            Fields::new()
                .row("scope", format!("{:?}", result.scope).to_lowercase())
                .row(
                    "patch",
                    result.patch.clone().unwrap_or_else(|| "repository".into()),
                )
                .row("checked paths", display_list(&result.checked_paths))
                .row(
                    "canonical",
                    result
                        .canonical_base
                        .clone()
                        .unwrap_or_else(|| "n/a".into()),
                )
                .row(
                    "stack base",
                    result.stack_base.clone().unwrap_or_else(|| "n/a".into()),
                )
                .row(
                    "patch count",
                    result
                        .patch_count
                        .map_or_else(|| "n/a".into(), |value| value.to_string()),
                )
                .row(
                    "declared checks",
                    result
                        .declared_checks
                        .map_or_else(|| "n/a".into(), |value| value.to_string()),
                )
                .row(
                    "source tree",
                    result.source_tree.clone().unwrap_or_else(|| "n/a".into()),
                ),
        )
}

fn append_patch_list(document: Document, result: &PatchListResult) -> Document {
    append_patch_rows(document, &result.patches)
}

fn append_patch_rows(document: Document, patches: &[PatchSummary]) -> Document {
    if patches.is_empty() {
        return document.paragraph(Text::new().muted("no patches"));
    }
    let table = patches.iter().fold(
        Table::new([
            Column::text("state"),
            Column::id("patch"),
            Column::text("layer"),
            Column::text("commit"),
            Column::text("active"),
        ]),
        |table, patch| {
            table.row([
                patch.state.clone(),
                patch.name.clone(),
                format!("{:?}", patch.layer).to_lowercase(),
                patch.commit.clone().unwrap_or_else(|| "draft".into()),
                if patch.active { "yes".into() } else { String::new() },
            ])
        },
    );
    document.table(table)
}

fn append_patch_show(document: Document, result: &PatchShowResult) -> Document {
    document.fields(
        Fields::new()
            .row("patch", result.patch.name.clone())
            .row("layer", format!("{:?}", result.patch.layer).to_lowercase())
            .row("purpose", result.patch.purpose.clone())
            .row("upstream status", result.patch.upstream_status.clone())
            .row("drop when", result.patch.drop_when.clone())
            .row(
                "trailers",
                display_list(
                    &result
                        .patch
                        .trailers
                        .iter()
                        .map(|trailer| format!("{}: {}", trailer.key, trailer.text))
                        .collect::<Vec<_>>(),
                ),
            )
            .row("scope", display_list(&result.patch.scope))
            .row(
                "commit",
                result.commit.clone().unwrap_or_else(|| "draft".into()),
            )
            .row("changed paths", display_list(&result.changed_paths))
            .row(
                "export",
                result.export.clone().unwrap_or_else(|| "none".into()),
            )
            .row("active", result.active.to_string()),
    )
}

fn append_operation(document: Document, result: &OperationStatusResult) -> Document {
    let body = result.operation.as_ref().map_or_else(
        || Document::new().paragraph(Text::new().muted("none")),
        |operation| {
            Document::new().fields(
                Fields::new()
                    .row("id", operation.id.clone())
                    .row("command", format!("{:?}", operation.command).to_lowercase())
                    .row("phase", operation.phase.clone())
                    .row("recovery", operation.recovery.tag.clone())
                    .row("next", display_list(&operation.next_actions)),
            )
        },
    );
    document.section(Section::new("operation", body))
}

fn present_error(command: &str, error: &ApiError) -> Document {
    let mut fields = Fields::new().row("code", error.code.to_string());
    for cause in &error.causes {
        fields = fields.row("caused by", cause.clone());
    }
    if let Some(command) = &error.suggested_command {
        fields = fields.row("next", Text::new().code(command.clone()));
    }
    Document::new()
        .heading(format!("forkctl · {command} · error"))
        .notice(UiNotice::new(NoticeLevel::Error, error.message.clone()))
        .fields(fields)
}

fn display_list(values: &[String]) -> String {
    if values.is_empty() { "none".into() } else { values.join(", ") }
}
