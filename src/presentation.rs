use ctl_core::{Document, Outcome, Present, doc};
use serde::{Serialize, Serializer};

use crate::{
    protocol::{
        ApiError, ApiErrorCode, ApiResponse, CheckResult, CommandResult, ExecutionMode,
        PatchShowResult, PatchSummary, PublishResult, StatusResult,
    },
    state::OperationState,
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
            Self::Json(value) => doc! { verbatim { value.to_string() } },
            Self::Text(value) => doc! { verbatim { value.as_str() } },
        }
    }

    fn outcome(&self) -> Outcome {
        match self {
            Self::Response {
                response,
                update_notice: _,
                error_stream: ErrorStream::Stderr,
            } => match response.as_ref() {
                ApiResponse::Error {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    error: _,
                } => Outcome::Error,
                ApiResponse::Success {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    outcome: _,
                } => Outcome::Success,
            },
            Self::Response {
                response: _,
                update_notice: _,
                error_stream: ErrorStream::Stdout,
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
            } => match response.as_ref() {
                ApiResponse::Error {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    error,
                } if matches!(error.code, ApiErrorCode::InvalidRequest) => 2,
                ApiResponse::Error {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    error: _,
                } => Outcome::Error.default_exit_code(),
                ApiResponse::Success {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    outcome: _,
                } => Outcome::Success.default_exit_code(),
            },
            Self::Json(_) | Self::Text(_) => Outcome::Success.default_exit_code(),
        }
    }
}

fn present_response(response: &ApiResponse, update_notice: Option<&str>) -> Document {
    match response {
        ApiResponse::Success {
            protocol_version: _,
            command,
            mode,
            outcome,
        } => doc! {
            h { "forkctl · " #(command) }
            @if (*mode == ExecutionMode::Plan) {
                notice(success) { "mutation plan ready; no state changed" }
            }
            (present_result(&outcome.result))
            @for notice in &outcome.notices {
                notice(warning, format!("{:?}", notice.code)) { (notice.message.as_str()) }
            }
            @if let Some(message) = update_notice {
                notice(warning) { (message) }
            }
        },
        ApiResponse::Error {
            protocol_version: _,
            command,
            mode: _,
            error,
        } => present_error(command, error),
    }
}

fn present_result(result: &CommandResult) -> Document {
    match result {
        CommandResult::Init(result) => doc! {
            fields {
                "created" => result.created.to_string(),
                "hydrated" => result.hydrated.to_string(),
                "manifest" => result.manifest.as_str(),
                "base" => result.base_target.commit.as_str(),
                "bookkeeping" => result.bookkeeping_commit.as_str(),
            }
        },
        CommandResult::Status(result) => present_status(result),
        CommandResult::Check(result) => present_check(result),
        CommandResult::PatchList(_)
        | CommandResult::PatchShow(_)
        | CommandResult::PatchCreate(_)
        | CommandResult::PatchSelect(_)
        | CommandResult::PatchEdit(_)
        | CommandResult::PatchRefresh(_)
        | CommandResult::PatchFinish(_)
        | CommandResult::PatchRemove(_)
        | CommandResult::PatchDisable(_)
        | CommandResult::PatchEnable(_) => present_patch_result(result),
        CommandResult::ContractEdit(result) => doc! {
            fields {
                "allowed base globs" => result.contracts.allow_base.len().to_string(),
                "required text assertions" => result.contracts.required_text.len().to_string(),
                "check" => "passed",
            }
        },
        CommandResult::Upgrade(result) => doc! {
            fields {
                "from schema" => result.from_schema.to_string(),
                "to schema" => result.to_schema.to_string(),
                @if (result.check.is_none()) {
                    "manifest" => "already current",
                } else {
                    "generated" => display_list(&result.generated_paths),
                    "check" => "passed",
                }
            }
        },
        CommandResult::Rebase(result) => doc! {
            fields {
                "target" => result.selected_target.as_str(),
                "old tip" => result.recovery.0.old_tip.as_str(),
                "new tip" => result.new_tip.as_str(),
                "recovery" => result.recovery.0.tag.as_str(),
                "report" => result.report_path.as_str(),
                "dropped" => display_list(&result.dropped_patches),
                "paths changed" => display_list(&result.path_changed_patches),
            }
        },
        CommandResult::Publish(result) => present_publish(result),
        CommandResult::OperationStatus(result) => present_operation(result.operation.as_ref()),
        CommandResult::OperationContinue(result) => doc! {
            fields {
                "operation" => result
                    .operation
                    .as_ref()
                    .map_or("completed", |value| value.id.as_str()),
            }
        },
        CommandResult::OperationAbort(result) => doc! {
            fields {
                "operation" => result.operation_id.as_str(),
                "restored tip" => result.restored_tip.as_str(),
            }
        },
        CommandResult::Plan(result) => doc! {
            fields {
                "command" => result.command.as_str(),
                "reads" => display_list(&result.reads),
                "writes" => display_list(&result.writes),
                "hooks" => display_list(&result.hooks),
                "ref updates" => display_list(&result.ref_updates),
                "paths" => display_list(&result.paths),
                "confirmation" => if result.requires_confirmation {
                    "required"
                } else {
                    "not required"
                },
            }
        },
    }
}

fn present_patch_result(result: &CommandResult) -> Document {
    match result {
        CommandResult::PatchList(result) => present_patch_rows(&result.patches),
        CommandResult::PatchShow(result) => present_patch_show(result),
        CommandResult::PatchCreate(result) => doc! {
            fields {
                "active patch" => result.active_patch.name(),
            }
        },
        CommandResult::PatchSelect(result) => doc! {
            fields {
                "previous" => result.previous.as_ref().map_or("none", |value| value.name()),
                "active patch" => result.active_patch.name(),
            }
        },
        CommandResult::PatchEdit(result) => doc! {
            fields {
                "patch" => result.patch.name.as_str(),
                "old commit" => result.old_commit.as_str(),
                "new commit" => result.new_commit.as_str(),
                "generated" => display_list(&result.generated_paths),
            }
        },
        CommandResult::PatchRefresh(result) => doc! {
            fields {
                "patch" => result.patch.as_str(),
                "captured" => display_list(&result.captured_paths),
                "old commit" => result.old_commit.as_deref().unwrap_or("draft"),
                "new commit" => result.new_commit.as_str(),
                "generated" => display_list(&result.generated_paths),
            }
        },
        CommandResult::PatchFinish(result) => doc! {
            fields {
                "patch" => result.patch.as_str(),
                "check" => "passed",
            }
        },
        CommandResult::PatchRemove(result)
        | CommandResult::PatchDisable(result)
        | CommandResult::PatchEnable(result) => doc! {
            fields {
                "patch" => result.patch.as_str(),
                "former commit" => result.commit.as_str(),
                "new tip" => result.new_tip.as_str(),
                "recovery" => result.recovery_tag.as_str(),
                "check" => "passed",
            }
        },
        CommandResult::Init(_)
        | CommandResult::Status(_)
        | CommandResult::Check(_)
        | CommandResult::ContractEdit(_)
        | CommandResult::Upgrade(_)
        | CommandResult::Rebase(_)
        | CommandResult::Publish(_)
        | CommandResult::OperationStatus(_)
        | CommandResult::OperationContinue(_)
        | CommandResult::OperationAbort(_)
        | CommandResult::Plan(_) => Document::new(),
    }
}

fn present_publish(result: &PublishResult) -> Document {
    let publication = match (
        result.already_published,
        result.proposal_branch.as_deref(),
        result.fast_forward,
    ) {
        (true, _, _) => "already published".to_owned(),
        (false, Some(branch), _) => format!(
            "proposal {}",
            result.proposal_url.as_deref().unwrap_or(branch)
        ),
        (false, None, true) => "fast-forward".to_owned(),
        (false, None, false) => "leased rewrite".to_owned(),
    };
    let recovery = if result.recovery_tags.is_empty() {
        "not required".to_owned()
    } else {
        result.recovery_tags.join(", ")
    };
    doc! {
        fields {
            "branch" => result.branch.as_str(),
            "head" => result.head.as_str(),
            "mode" => result.mode.to_string(),
            "publication" => publication,
            "recovery" => recovery,
            "lease" => result.expected_lease.as_str(),
        }
    }
}

fn present_status(result: &StatusResult) -> Document {
    let branch = result.current_branch.as_deref().unwrap_or("detached");
    let downstream_sha = result.downstream_sha.as_deref().unwrap_or("unavailable");
    let check_status = if result.check.ok {
        "passed"
    } else {
        result.check.message.as_deref().unwrap_or("failed")
    };
    doc! {
        fields {
            "repository" => result.repository.as_str(),
            "manifest" => result.manifest.as_str(),
            "branch" => { #(branch) " (declared " #(result.downstream.0.branch) ")" },
            "publish" => result.downstream.0.publish.to_string(),
            "downstream" => { #(result.downstream.0.remote) " " #(downstream_sha) },
            "base" => { #(result.base.0.target.selector) " " #(result.base.0.stack) },
            "active" => result
                .active_patch
                .as_ref()
                .map_or("none", |value| value.name()),
            "staged" => display_list(&result.worktree.staged),
            "unstaged" => display_list(&result.worktree.unstaged),
            "untracked" => display_list(&result.worktree.untracked),
            "check" => check_status,
        }
        (present_patch_rows(&result.patches))
        (present_operation(result.operation.as_ref()))
    }
}

fn present_check(result: &CheckResult) -> Document {
    doc! {
        notice(success) { "check passed" }
        fields {
            "scope" => format!("{:?}", result.scope).to_lowercase(),
            "patch" => result.patch.as_deref().unwrap_or("repository"),
            "checked paths" => display_list(&result.checked_paths),
            "canonical" => result.canonical_base.as_deref().unwrap_or("n/a"),
            "stack base" => result.stack_base.as_deref().unwrap_or("n/a"),
            "patch count" => result
                .patch_count
                .map_or_else(|| "n/a".to_owned(), |value| value.to_string()),
            "declared checks" => result
                .declared_checks
                .map_or_else(|| "n/a".to_owned(), |value| value.to_string()),
            "source tree" => result.source_tree.as_deref().unwrap_or("n/a"),
        }
    }
}

fn present_patch_rows(patches: &[PatchSummary]) -> Document {
    doc! {
        @if (patches.is_empty()) {
            p { muted("no patches") }
        } else {
            table {
                head { "state", id("patch"), "layer", "commit", "active" }
                @for patch in patches {
                    row {
                        patch.state.as_str(),
                        patch.name.as_str(),
                        format!("{:?}", patch.layer).to_lowercase(),
                        patch.commit.as_deref().unwrap_or("draft"),
                        if patch.active { "yes" } else { "" },
                    }
                }
            }
        }
    }
}

fn present_patch_show(result: &PatchShowResult) -> Document {
    let trailers: Vec<String> = result
        .patch
        .trailers
        .iter()
        .map(|trailer| format!("{}: {}", trailer.key, trailer.text))
        .collect();
    doc! {
        fields {
            "patch" => result.patch.name.as_str(),
            "layer" => format!("{:?}", result.patch.layer).to_lowercase(),
            "purpose" => result.patch.purpose.as_str(),
            "upstream status" => result.patch.upstream_status.as_str(),
            "drop when" => result.patch.drop_when.as_str(),
            "trailers" => display_list(&trailers),
            "scope" => display_list(&result.patch.scope),
            "commit" => result.commit.as_deref().unwrap_or("draft"),
            "changed paths" => display_list(&result.changed_paths),
            "export" => result.export.as_deref().unwrap_or("none"),
            "active" => result.active.to_string(),
        }
    }
}

fn present_operation(operation: Option<&OperationState>) -> Document {
    doc! {
        section("operation") {
            @if let Some(operation) = operation {
                fields {
                    "id" => operation.id.as_str(),
                    "command" => operation.command.as_str(),
                    "phase" => operation.phase.as_str(),
                    "recovery" => operation.recovery.tag.as_str(),
                    "next" => display_list(&operation.next_actions),
                }
            } else {
                p { muted("none") }
            }
        }
    }
}

fn present_error(command: &str, error: &ApiError) -> Document {
    doc! {
        h { "forkctl · " #(command) " · error" }
        notice(error) { (error.message.as_str()) }
        fields {
            "code" => error.code.to_string(),
            @for cause in &error.causes {
                "caused by" => cause.as_str(),
            }
            @if let Some(suggested) = &error.suggested_command {
                "next" => { code(suggested) },
            }
        }
    }
}

fn display_list(values: &[String]) -> String {
    if values.is_empty() { "none".to_owned() } else { values.join(", ") }
}

#[cfg(test)]
mod tests;
