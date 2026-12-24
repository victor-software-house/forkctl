//! Audited downstream patch stacks, delegated to `git` and `stg`.
// Production code reports failures as errors; tests may still panic.
#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

mod app;
mod cli;
mod completion;
mod error;
mod ledger;
mod manifest;
mod manifest_codec;
mod manifest_edit;
mod manifest_upgrade;
mod presentation;
mod process;
mod proposal;
mod protocol;
mod report;
mod state;
mod update;

use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, io};

use anyhow::{Context, Result};
use app::App;
use clap::CommandFactory;
use clap_complete::CompleteEnv;
use cli::{Cli, CliAction, Command, CompletionShell, skill};
use ctl_core::{App as Chassis, ColorMode, FormatName, View, format};
use error::{AppError, AppResult, DomainError};
#[cfg(target_env = "musl")]
use mimalloc::MiMalloc;
use presentation::{ErrorStream, Report};
use process::OperatorOutput;
use protocol::{
    ApiError, ApiErrorCode, ApiInvocation, ApiRequest, ApiResponse, CommandResult, ErrorDetails,
    ExecutionMode, Outcome, PROTOCOL_VERSION,
};
use usage::Spec;
use usage::complete::{CompleteOptions, complete};

const DEFAULT_MANIFEST: &str = "patches/fork.yaml";

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

fn chassis() -> Chassis<Cli> {
    Chassis::<Cli>::new("forkctl")
        .mounted_as("fork")
        .command_metas(skill::command_meta())
        .skill(skill::doc())
        .usage_spec(|command, bin| usage_spec(&command, bin))
        .before_parse(complete_from_environment)
        .view(select_view)
}

fn main() -> ExitCode {
    chassis().run(execute_cli)
}

fn complete_from_environment(args: &[OsString]) -> Option<ExitCode> {
    let current_dir = env::current_dir().ok();
    match CompleteEnv::with_factory(Cli::command)
        .try_complete(args.iter().cloned(), current_dir.as_deref())
    {
        Ok(true) => Some(ExitCode::SUCCESS),
        Ok(false) => None,
        Err(error) => {
            let code = u8::try_from(error.exit_code()).map_or(ExitCode::FAILURE, ExitCode::from);
            let _ = error.print();
            Some(code)
        }
    }
}

fn select_view(cli: &Cli) -> View {
    match &cli.command {
        Some(Command::Api { command: _ }) => View::new(&format::JSON, ColorMode::Never),
        Some(Command::Completion { shell: _ } | Command::Candidates { subject: _ }) => {
            View::new(&format::PRETTY, ColorMode::Never)
        }
        _ => cli.output.view(),
    }
}

fn execute_cli(cli: Cli) -> Result<Report> {
    let manifest = cli.manifest.as_ref().map(|path| path.display().to_string());
    let written = select_view(&cli).format();
    let pretty = written == FormatName::PRETTY;
    let error_stream = if written == FormatName::JSON {
        ErrorStream::Stdout
    } else {
        ErrorStream::Stderr
    };
    let quiet = cli.output.quiet;
    let action = cli.into_action();
    Ok(match action {
        Ok(CliAction::ApiSchema(document)) => Report::json(protocol::schema_document(document)?),
        Ok(CliAction::ApiCall) => {
            Report::response(run_api_call(manifest.as_deref()), None, error_stream)
        }
        Ok(CliAction::Completion(shell)) => Report::text(completion_text(shell)?),
        Ok(CliAction::Candidates(subject)) => {
            Report::text(completion::candidate_lines(subject).join("\n"))
        }
        Ok(CliAction::Request { request, mode }) => {
            process::set_stream_operator_output(if pretty {
                OperatorOutput::Streamed
            } else {
                OperatorOutput::Buffered
            });
            let command = request.command();
            let response = execute(manifest.as_deref(), *request, mode).map_or_else(
                |error| ApiResponse::error(command, mode, api_error(&error)),
                |outcome| ApiResponse::success(command, mode, outcome),
            );
            let update_notice = matches!(
                response,
                ApiResponse::Success {
                    protocol_version: _,
                    command: _,
                    mode: _,
                    operation_id: _,
                    result: _,
                    notices: _,
                }
            )
            .then(|| (pretty && !quiet).then(update::available_notice).flatten())
            .flatten();
            Report::response(response, update_notice, error_stream)
        }
        Err(error) => Report::response(
            ApiResponse::error("cli", ExecutionMode::Execute, request_error(&error)),
            None,
            error_stream,
        ),
    })
}

fn execute(manifest: Option<&str>, request: ApiRequest, mode: ExecutionMode) -> AppResult<Outcome> {
    if request.is_read_only() && mode == ExecutionMode::Plan {
        return Err(DomainError::invalid_request(format!(
            "read-only command {} does not support plan mode",
            request.command()
        ))
        .into());
    }
    let manifest = manifest.map_or_else(|| PathBuf::from(DEFAULT_MANIFEST), PathBuf::from);
    let mut app = App::discover(&manifest)?;
    // Every run names each limit the repository loosens; it is the operator's
    // only signal.
    for warning in &app.input_warnings {
        eprintln!("forkctl: warning: {warning}");
    }
    let result = match request {
        ApiRequest::Init(args) => app.init(args, mode)?,
        ApiRequest::Status(_) => CommandResult::Status(Box::new(app.status()?)),
        ApiRequest::Check(args) => CommandResult::Check(app.check(&args)?),
        ApiRequest::PatchList(_) => CommandResult::PatchList(app.patch_list()?),
        ApiRequest::PatchShow(args) => CommandResult::PatchShow(app.patch_show(&args)?),
        ApiRequest::PatchCreate(args) => app.patch_create(args, mode)?,
        ApiRequest::PatchSelect(args) => app.patch_select(&args.patch, mode)?,
        ApiRequest::PatchEdit(args) => app.patch_edit(args, mode)?,
        ApiRequest::PatchRefresh(args) => app.patch_refresh(args, mode)?,
        ApiRequest::PatchFinish(args) => app.patch_finish(&args, mode)?,
        ApiRequest::PatchRemove(args) => app.patch_remove(args, mode)?,
        ApiRequest::PatchDisable(args) => app.patch_disable(args, mode)?,
        ApiRequest::PatchEnable(args) => app.patch_enable(&args.patch, mode)?,
        ApiRequest::ContractEdit(args) => app.contract_edit(args, mode)?,
        ApiRequest::Upgrade(_) => app.upgrade(mode)?,
        ApiRequest::Rebase(args) => app.rebase(&args.onto, mode)?,
        ApiRequest::Publish(args) => app.publish(&args, mode)?,
        ApiRequest::OperationStatus(_) => {
            CommandResult::OperationStatus(Box::new(app.operation_status()?))
        }
        ApiRequest::OperationContinue(_) => app.operation_continue(mode)?,
        ApiRequest::OperationAbort(args) => app.operation_abort(&args, mode)?,
    };
    let operation_id = app.read_operation()?.map(|operation| operation.id);
    Ok(Outcome::new(result).with_optional_operation(operation_id))
}

fn run_api_call(manifest: Option<&str>) -> ApiResponse {
    match read_invocation() {
        Err(error) => ApiResponse::error("api.call", ExecutionMode::Execute, request_error(&error)),
        Ok(invocation) if invocation.protocol_version != PROTOCOL_VERSION => ApiResponse::error(
            invocation.request.command(),
            invocation.mode,
            ApiError {
                code: ApiErrorCode::UnsupportedProtocol,
                message: format!(
                    "unsupported protocol version: {}",
                    invocation.protocol_version
                ),
                causes: Vec::new(),
                details: ErrorDetails::Request {
                    field: Some("protocol_version".into()),
                    issue: format!("expected {PROTOCOL_VERSION}"),
                },
                retryable: false,
                suggested_command: Some("forkctl api schema".into()),
            },
        ),
        Ok(invocation) => {
            let command = invocation.request.command();
            execute(
                invocation.manifest.as_deref().or(manifest),
                invocation.request,
                invocation.mode,
            )
            .map_or_else(
                |error| ApiResponse::error(command, invocation.mode, api_error(&error)),
                |outcome| ApiResponse::success(command, invocation.mode, outcome),
            )
        }
    }
}

fn usage_spec(command: &clap::Command, bin: &str) -> String {
    usage_document(command, bin).to_string()
}

fn usage_document(command: &clap::Command, bin: &str) -> Spec {
    let mut spec = Spec::from(command);
    bin.clone_into(&mut spec.name);
    bin.clone_into(&mut spec.bin);
    let candidate_command = if bin == "forkctl" {
        "forkctl".to_owned()
    } else {
        format!("mise run --quiet {bin} --")
    };
    add_usage_completions(&mut spec, &candidate_command);
    spec
}

fn add_usage_completions(spec: &mut Spec, candidate_command: &str) {
    use usage::SpecComplete;
    let entries: &[(&[&str], &str, &str)] = &[
        (&["check"], "patch", "patch"),
        (&["patch", "show"], "name", "patch"),
        (&["patch", "select"], "name", "patch"),
        (&["patch", "edit"], "name", "patch"),
        (&["patch", "refresh"], "name", "patch"),
        (&["patch", "finish"], "name", "patch"),
        (&["rebase"], "onto", "ref"),
        (&["init"], "base", "ref"),
        (&["init"], "upstream_remote", "remote"),
        (&["init"], "downstream_remote", "remote"),
    ];
    for (path, name, subject) in entries {
        let mut command = &mut spec.cmd;
        for segment in *path {
            let Some(next) = command.subcommands.get_mut(*segment) else {
                break;
            };
            command = next;
        }
        command.complete.insert(
            (*name).to_owned(),
            SpecComplete::new(*name)
                .run(format!("{candidate_command} __candidates {subject}"))
                .descriptions(true),
        );
    }
}

fn completion_text(shell: CompletionShell) -> Result<String> {
    use clap_complete::env::{Bash, Elvish, EnvCompleter, Fish, Powershell, Zsh};

    let mut output = Vec::new();
    match shell {
        CompletionShell::Bash => {
            Bash.write_registration("COMPLETE", "forkctl", "forkctl", "forkctl", &mut output)?;
        }
        CompletionShell::Elvish => {
            Elvish.write_registration("COMPLETE", "forkctl", "forkctl", "forkctl", &mut output)?;
        }
        CompletionShell::Fish => {
            Fish.write_registration("COMPLETE", "forkctl", "forkctl", "forkctl", &mut output)?;
        }
        CompletionShell::Nu => {
            return complete(&CompleteOptions {
                usage_bin: "usage".to_owned(),
                shell: "nu".to_owned(),
                bin: "forkctl".to_owned(),
                cache_key: Some(env!("CARGO_PKG_VERSION").to_owned()),
                spec: Some(usage_document(&Cli::command(), "forkctl")),
                usage_cmd: None,
                source_file: None,
            })
            .context("generate Nu completion");
        }
        CompletionShell::Powershell => {
            Powershell.write_registration(
                "COMPLETE",
                "forkctl",
                "forkctl",
                "forkctl",
                &mut output,
            )?;
        }
        CompletionShell::Zsh => {
            Zsh.write_registration("COMPLETE", "forkctl", "forkctl", "forkctl", &mut output)?;
        }
    }
    String::from_utf8(output).context("completion registration is UTF-8")
}

fn read_invocation() -> Result<ApiInvocation> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .context("read API invocation from stdin")?;
    serde_json::from_str(&input).context("parse API invocation")
}

fn request_error(error: &anyhow::Error) -> ApiError {
    ApiError {
        code: ApiErrorCode::InvalidRequest,
        message: error.to_string(),
        causes: error.chain().skip(1).map(ToString::to_string).collect(),
        details: ErrorDetails::Request {
            field: None,
            issue: error.to_string(),
        },
        retryable: false,
        suggested_command: None,
    }
}

fn api_error(error: &AppError) -> ApiError {
    error.to_api_error()
}

trait OutcomeExt {
    fn with_optional_operation(self, operation_id: Option<String>) -> Self;
}

impl OutcomeExt for Outcome {
    fn with_optional_operation(mut self, operation_id: Option<String>) -> Self {
        self.operation_id = operation_id;
        self
    }
}
