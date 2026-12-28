pub(crate) mod skill;

use std::path::PathBuf;

use anyhow::{Context, ensure};
use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum, ValueHint};
use ctl_core::{DryRunArgs, EnvPrefix, FormatName, OutputArgs, text::StrExt};

use crate::{
    completion::{CompletionSubject, patch_completer, ref_completer},
    manifest::{Check, CheckStage, Patch, PublishMode, RequiredText, Trailer},
    protocol::{
        ApiRequest, CaptureSource, CheckArgs, CheckEdit, CheckScope, ContractEditArgs, EmptyArgs,
        ExecutionMode, InitArgs, OperationAbortArgs, PatchEditArgs, PatchName, PatchRefreshArgs,
        PatchTarget, PatchTransitionArgs, PublishArgs, RebaseArgs, SchemaDocument, ScopeEdit,
    },
};

#[derive(Parser)]
#[command(
    version,
    about = "Maintain an explicit audited StGit downstream patch stack",
    arg_required_else_help = true,
    env_prefix = "FORKCTL"
)]
pub(crate) struct Cli {
    /// Manifest path; defaults to `patches/fork.yaml`.
    #[arg(short = 'm', long, global = true, value_hint = ValueHint::FilePath, help_heading = "Output")]
    pub manifest: Option<PathBuf>,

    #[command(flatten)]
    pub output: OutputArgs,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Bootstrap a new contract or hydrate a fresh clone.
    Init(InitCliArgs),
    /// Inspect repository, patch, worktree, check, and operation state.
    Status,
    /// Check the complete repository or the staged index.
    Check(CheckCliArgs),
    /// Create, inspect, select, edit, refresh, or finish patches.
    Patch {
        #[command(subcommand)]
        command: PatchCommand,
    },
    /// Replay the declared stack onto an exact upstream target.
    Rebase(RebaseCliArgs),
    /// Edit declarative repository contracts.
    Contract {
        #[command(subcommand)]
        command: ContractCommand,
    },
    /// Rewrite a manifest from forkctl 0.0.48 or earlier as this release's
    /// schema, and refresh the bookkeeping patch.
    Upgrade(DryRunArgs),
    /// Publish the managed branch using the repository default, or an explicit
    /// mode.
    Publish(PublishCliArgs),
    /// Inspect, continue, or abort the current operation.
    Operation {
        #[command(subcommand)]
        command: OperationCommand,
    },
    /// Generate shell completion registration.
    Completion {
        /// Shell whose registration script should be emitted.
        shell: CompletionShell,
    },
    /// Use the versioned local JSON API.
    Api {
        #[command(subcommand)]
        command: ApiCommand,
    },
    #[command(hide = true, name = "__candidates")]
    Candidates {
        #[arg(value_enum, value_name = "TYPE")]
        subject: CompletionSubject,
    },
}

#[derive(Args)]
pub(crate) struct InitCliArgs {
    #[command(flatten)]
    pub args: InitArgs,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Args)]
pub(crate) struct CheckCliArgs {
    /// Check the staged index against an explicit or active patch.
    #[arg(short = 's', long, help_heading = "Check scope")]
    pub staged: bool,
    /// Patch used by staged check; defaults to the active patch.
    #[arg(short = 'p', long, requires = "staged", help_heading = "Check scope", add = patch_completer())]
    pub patch: Option<String>,
}

#[derive(Subcommand)]
pub(crate) enum PatchCommand {
    /// List the declared series and active patch.
    List,
    /// Show one patch; defaults to the active patch.
    Show {
        /// Patch name; defaults to the active patch.
        #[arg(add = patch_completer())]
        name: Option<String>,
    },
    /// Record a metadata-only active patch draft.
    Create(PatchCreateCliArgs),
    /// Select an existing patch locally.
    Select {
        /// Existing patch to select.
        #[arg(add = patch_completer())]
        name: String,
        #[command(flatten)]
        execution: DryRunArgs,
    },
    /// Edit metadata or ownership scope.
    Edit(PatchEditCliArgs),
    /// Capture staged, owned, or path-limited changes.
    Refresh(PatchRefreshCliArgs),
    /// Run the full check and clear active state.
    Finish {
        /// Patch name; defaults to the active patch.
        #[arg(add = patch_completer())]
        name: Option<String>,
        #[command(flatten)]
        execution: DryRunArgs,
    },
    /// Permanently remove a patch while preserving recovery evidence.
    Remove(PatchTransitionCliArgs),
    /// Disable a patch while retaining enough evidence to re-enable it.
    Disable(PatchTransitionCliArgs),
    /// Re-enable a previously disabled patch.
    Enable {
        /// Disabled patch name.
        #[arg(add = patch_completer())]
        name: String,
        #[command(flatten)]
        execution: DryRunArgs,
    },
}

#[derive(Args)]
pub(crate) struct PatchTransitionCliArgs {
    #[command(flatten)]
    pub args: PatchTransitionArgs,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Args)]
pub(crate) struct PatchCreateCliArgs {
    #[command(flatten)]
    pub patch: Patch,
    /// Restrict a declared check as NAME=GLOB, defaulting to the patch scope;
    /// repeatable.
    #[arg(short = 'g', long = "check-glob", help_heading = "Checks", value_parser = parse_check_glob)]
    pub check_globs: Vec<(String, String)>,
    /// Tree a declared check observes as NAME=stack|patch: the applied stack
    /// (the default) or its own patch commit; repeatable.
    #[arg(long = "check-at", help_heading = "Checks", value_parser = parse_check_stage)]
    pub check_stages: Vec<(String, CheckStage)>,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Args)]
#[command(group(
    ArgGroup::new("scope_edit")
        .args(["set_scope", "add_scope", "remove_scope"])
        .multiple(true)
))]
pub(crate) struct PatchEditCliArgs {
    #[command(flatten)]
    pub args: PatchEditArgs,
    /// Replace the complete trailer list with KEY=VALUE trailers, such as
    /// `Co-authored-by=Name <email>`; repeatable, kept in order.
    #[arg(long = "trailer", help_heading = "Patch metadata", value_parser = parse_trailer)]
    pub trailers: Vec<Trailer>,
    /// Remove every extra commit trailer.
    #[arg(long, help_heading = "Patch metadata", conflicts_with = "trailers")]
    pub clear_trailers: bool,
    /// Replace complete ownership scope; repeatable.
    #[arg(short = 's', long, help_heading = "Ownership", conflicts_with_all = ["add_scope", "remove_scope"])]
    pub set_scope: Vec<String>,
    /// Add ownership globs; repeatable.
    #[arg(
        short = 'a',
        long,
        help_heading = "Ownership",
        conflicts_with = "set_scope"
    )]
    pub add_scope: Vec<String>,
    /// Remove exact ownership globs; repeatable.
    #[arg(
        short = 'r',
        long,
        help_heading = "Ownership",
        conflicts_with = "set_scope"
    )]
    pub remove_scope: Vec<String>,
    /// Replace the complete check set before adding supplied checks.
    #[arg(long, help_heading = "Checks")]
    pub clear_checks: bool,
    /// Declared check as NAME=COMMAND, where {files} expands to the checked
    /// files; repeatable.
    #[arg(short = 'C', long = "check", help_heading = "Checks", value_parser = parse_check)]
    pub checks: Vec<Check>,
    /// Restrict a declared check as NAME=GLOB, defaulting to the patch scope;
    /// repeatable.
    #[arg(short = 'g', long = "check-glob", help_heading = "Checks", value_parser = parse_check_glob)]
    pub check_globs: Vec<(String, String)>,
    /// Tree a declared check observes as NAME=stack|patch: the applied stack
    /// (the default) or its own patch commit; repeatable.
    #[arg(long = "check-at", help_heading = "Checks", value_parser = parse_check_stage)]
    pub check_stages: Vec<(String, CheckStage)>,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Args)]
#[command(group(
    ArgGroup::new("capture")
        .args(["staged", "all", "paths"])
        .multiple(false)
))]
pub(crate) struct PatchRefreshCliArgs {
    /// Patch name; defaults to the active patch.
    #[arg(add = patch_completer())]
    pub name: Option<String>,
    /// Explicitly select staged-index capture (the default).
    #[arg(short = 's', long, help_heading = "Capture")]
    pub staged: bool,
    /// Stage and capture every changed path owned by the patch.
    #[arg(short = 'a', long, help_heading = "Capture")]
    pub all: bool,
    /// Stage and capture an explicit Git pathspec; repeatable.
    #[arg(short = 'p', long = "path", help_heading = "Capture", value_hint = ValueHint::AnyPath)]
    pub paths: Vec<String>,
    /// Refresh a non-top patch and unapply every patch above it.
    /// Everyday follow-up work should be a new top patch instead.
    #[arg(long, help_heading = "Stack")]
    pub rewrite_below: bool,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Args)]
pub(crate) struct ContractEditCliArgs {
    #[command(flatten)]
    pub args: ContractEditArgs,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Subcommand)]
pub(crate) enum ContractCommand {
    /// Append contracts or clear and replace the complete contract set.
    Edit(ContractEditCliArgs),
}

#[derive(Args)]
pub(crate) struct RebaseCliArgs {
    /// Full upstream branch/tag ref or commit SHA.
    #[arg(short = 'o', long, help_heading = "Target", add = ref_completer())]
    pub onto: String,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Args)]
pub(crate) struct PublishCliArgs {
    /// Exact-lease rewrite. Overrides the repository default.
    #[arg(long, group = "publish_mode", help_heading = "Mode")]
    pub rewrite: bool,
    /// Keep the previous tip as an ancestor and fast-forward.
    #[arg(long, group = "publish_mode", help_heading = "Mode")]
    pub append: bool,
    /// Push a leased net-tree proposal branch and open or update its draft PR
    /// via the GitHub API.
    #[arg(long, group = "publish_mode", help_heading = "Mode")]
    pub propose: bool,
    #[command(flatten)]
    pub args: PublishArgs,
    #[command(flatten)]
    pub execution: DryRunArgs,
}

#[derive(Subcommand)]
pub(crate) enum OperationCommand {
    /// Show the current operation and exact next actions.
    Status,
    /// Resume after operator conflict resolution.
    Continue(DryRunArgs),
    /// Restore the recorded old state.
    Abort {
        /// Confirm destructive restoration of the recorded old state.
        #[arg(short = 'y', long)]
        yes: bool,
        #[command(flatten)]
        execution: DryRunArgs,
    },
}

#[derive(Subcommand)]
pub(crate) enum ApiCommand {
    /// Emit JSON Schema 2020-12.
    Schema {
        /// Schema document to emit.
        #[arg(short = 'd', long, value_enum, default_value = "bundle")]
        document: SchemaDocument,
    },
    /// Read one invocation from stdin and emit one response.
    Call,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum CompletionShell {
    Bash,
    Elvish,
    Fish,
    /// Also spelled `nushell`, the name packslip and mise use.
    #[value(alias = "nushell")]
    Nu,
    /// Also spelled `pwsh`, the name packslip and mise use.
    #[value(alias = "pwsh")]
    Powershell,
    Zsh,
}

pub(crate) enum CliAction {
    Request {
        request: Box<ApiRequest>,
        mode: ExecutionMode,
    },
    ApiSchema(SchemaDocument),
    ApiCall,
    Completion(CompletionShell),
    Candidates(CompletionSubject),
}

impl Cli {
    pub(crate) fn into_action(self) -> anyhow::Result<CliAction> {
        let command = self.command.context("a command is required")?;
        let action = match command {
            Command::Init(cli) => CliAction::Request {
                request: Box::new(ApiRequest::Init(cli.args)),
                mode: mode(&cli.execution),
            },
            Command::Status => request(ApiRequest::Status(EmptyArgs::default())),
            Command::Check(args) => request(ApiRequest::Check(CheckArgs {
                scope: if args.staged { CheckScope::Staged } else { CheckScope::Repository },
                patch: args.patch,
            })),
            Command::Patch { command } => patch_action(command)?,
            Command::Rebase(args) => CliAction::Request {
                request: Box::new(ApiRequest::Rebase(RebaseArgs { onto: args.onto })),
                mode: mode(&args.execution),
            },
            Command::Contract { command } => match command {
                ContractCommand::Edit(cli) => CliAction::Request {
                    request: Box::new(ApiRequest::ContractEdit(cli.args)),
                    mode: mode(&cli.execution),
                },
            },
            Command::Upgrade(args) => CliAction::Request {
                request: Box::new(ApiRequest::Upgrade(EmptyArgs::default())),
                mode: mode(&args),
            },
            Command::Publish(mut cli) => {
                cli.args.mode = match (cli.rewrite, cli.append, cli.propose) {
                    (true, false, false) => Some(PublishMode::Rewrite),
                    (false, true, false) => Some(PublishMode::Append),
                    (false, false, true) => Some(PublishMode::Propose),
                    _ => None,
                };
                CliAction::Request {
                    request: Box::new(ApiRequest::Publish(cli.args)),
                    mode: mode(&cli.execution),
                }
            }
            Command::Operation { command } => operation_action(command),
            Command::Completion { shell } => CliAction::Completion(shell),
            Command::Api { command } => match command {
                ApiCommand::Schema { document } => CliAction::ApiSchema(document),
                ApiCommand::Call => CliAction::ApiCall,
            },
            Command::Candidates { subject } => CliAction::Candidates(subject),
        };
        ensure!(
            !(self.output.quiet && self.output.view().format() == FormatName::JSON),
            "--quiet conflicts with --format json"
        );
        Ok(action)
    }
}

fn scope_edit(set: Vec<String>, add: Vec<String>, remove: Vec<String>) -> Option<ScopeEdit> {
    if set.is_empty() {
        (!add.is_empty() || !remove.is_empty()).then_some(ScopeEdit::AddRemove { add, remove })
    } else {
        Some(ScopeEdit::Set { patterns: set })
    }
}

fn patch_edit_action(mut cli: PatchEditCliArgs) -> anyhow::Result<CliAction> {
    let declared = declared_checks(cli.checks, cli.check_globs, cli.check_stages)?;
    ensure!(
        cli.args.layer.is_some()
            || cli.args.purpose.is_some()
            || cli.args.upstream_status.is_some()
            || cli.args.drop_when.is_some()
            || !cli.trailers.is_empty()
            || cli.clear_trailers
            || !cli.set_scope.is_empty()
            || !cli.add_scope.is_empty()
            || !cli.remove_scope.is_empty()
            || cli.clear_checks
            || !declared.is_empty(),
        "patch edit requires at least one metadata, trailer, scope, or check change"
    );
    // --clear-trailers conflicts with --trailer, so it always sets an empty
    // list.
    cli.args.trailers = (cli.clear_trailers || !cli.trailers.is_empty()).then_some(cli.trailers);
    cli.args.checks = if cli.clear_checks {
        Some(CheckEdit::Set { checks: declared })
    } else if declared.is_empty() {
        None
    } else {
        Some(CheckEdit::Add { checks: declared })
    };
    cli.args.scope = scope_edit(cli.set_scope, cli.add_scope, cli.remove_scope);
    Ok(CliAction::Request {
        request: Box::new(ApiRequest::PatchEdit(cli.args)),
        mode: mode(&cli.execution),
    })
}

fn patch_action(command: PatchCommand) -> anyhow::Result<CliAction> {
    Ok(match command {
        PatchCommand::List => request(ApiRequest::PatchList(EmptyArgs::default())),
        PatchCommand::Show { name } => request(ApiRequest::PatchShow(PatchTarget { patch: name })),
        PatchCommand::Create(mut cli) => {
            cli.patch.checks =
                declared_checks(cli.patch.checks, cli.check_globs, cli.check_stages)?;
            CliAction::Request {
                request: Box::new(ApiRequest::PatchCreate(cli.patch)),
                mode: mode(&cli.execution),
            }
        }
        PatchCommand::Select { name, execution } => CliAction::Request {
            request: Box::new(ApiRequest::PatchSelect(PatchName { patch: name })),
            mode: mode(&execution),
        },
        PatchCommand::Edit(args) => patch_edit_action(args)?,
        PatchCommand::Refresh(args) => {
            let capture = if args.all {
                CaptureSource::All
            } else if args.paths.is_empty() {
                CaptureSource::Staged
            } else {
                CaptureSource::Paths {
                    pathspecs: args.paths,
                }
            };
            let mut refresh = PatchRefreshArgs::new(args.name, capture);
            refresh.rewrite_below = args.rewrite_below;
            CliAction::Request {
                request: Box::new(ApiRequest::PatchRefresh(refresh)),
                mode: mode(&args.execution),
            }
        }
        PatchCommand::Finish { name, execution } => CliAction::Request {
            request: Box::new(ApiRequest::PatchFinish(PatchTarget { patch: name })),
            mode: mode(&execution),
        },
        PatchCommand::Remove(cli) => CliAction::Request {
            request: Box::new(ApiRequest::PatchRemove(cli.args)),
            mode: mode(&cli.execution),
        },
        PatchCommand::Disable(cli) => CliAction::Request {
            request: Box::new(ApiRequest::PatchDisable(cli.args)),
            mode: mode(&cli.execution),
        },
        PatchCommand::Enable { name, execution } => CliAction::Request {
            request: Box::new(ApiRequest::PatchEnable(PatchName { patch: name })),
            mode: mode(&execution),
        },
    })
}

fn operation_action(command: OperationCommand) -> CliAction {
    match command {
        OperationCommand::Status => request(ApiRequest::OperationStatus(EmptyArgs::default())),
        OperationCommand::Continue(args) => CliAction::Request {
            request: Box::new(ApiRequest::OperationContinue(EmptyArgs::default())),
            mode: mode(&args),
        },
        OperationCommand::Abort { yes, execution } => CliAction::Request {
            request: Box::new(ApiRequest::OperationAbort(OperationAbortArgs {
                confirmed: yes,
            })),
            mode: mode(&execution),
        },
    }
}

fn request(request: ApiRequest) -> CliAction {
    CliAction::Request {
        request: Box::new(request),
        mode: ExecutionMode::Execute,
    }
}

pub(crate) fn parse_required_text(value: &str) -> Result<RequiredText, String> {
    let (path, contains) = value
        .split_once('=')
        .ok_or_else(|| "required text must use PATH=TEXT".to_owned())?;
    if path.is_blank() || contains.is_blank() {
        return Err("required text path and text must be non-empty".into());
    }
    Ok(RequiredText {
        path: path.to_owned(),
        contains: contains.to_owned(),
    })
}

pub(crate) fn parse_check(value: &str) -> Result<Check, String> {
    let (name, run) = split_named(value, "COMMAND")?;
    Ok(Check {
        name,
        run,
        glob: Vec::new(),
        at: CheckStage::default(),
    })
}

pub(crate) fn parse_trailer(value: &str) -> Result<Trailer, String> {
    match value.split_once('=') {
        Some((key, text)) if !key.is_empty() && !text.is_empty() => Ok(Trailer {
            key: key.to_owned(),
            text: text.to_owned(),
        }),
        _ => Err("expected KEY=VALUE".into()),
    }
}

fn parse_check_glob(value: &str) -> Result<(String, String), String> {
    split_named(value, "GLOB")
}

fn parse_check_stage(value: &str) -> Result<(String, CheckStage), String> {
    let (name, stage) = split_named(value, "stack|patch")?;
    let stage = match stage.as_str() {
        "stack" => CheckStage::Stack,
        "patch" => CheckStage::Patch,
        other => return Err(format!("expected stack or patch, found {other}")),
    };
    Ok((name, stage))
}

fn split_named(value: &str, label: &str) -> Result<(String, String), String> {
    let (name, rest) = value
        .split_once('=')
        .ok_or_else(|| format!("expected NAME={label}"))?;
    if name.is_empty() || rest.is_empty() {
        return Err(format!("expected NAME={label}"));
    }
    Ok((name.to_owned(), rest.to_owned()))
}

fn declared_checks(
    mut checks: Vec<Check>,
    globs: Vec<(String, String)>,
    stages: Vec<(String, CheckStage)>,
) -> anyhow::Result<Vec<Check>> {
    for (name, glob) in globs {
        let check = checks
            .iter_mut()
            .find(|check| check.name == name)
            .with_context(|| format!("--check-glob names an undeclared check: {name}"))?;
        if !check.glob.contains(&glob) {
            check.glob.push(glob);
        }
    }
    for (name, stage) in stages {
        let check = checks
            .iter_mut()
            .find(|check| check.name == name)
            .with_context(|| format!("--check-at names an undeclared check: {name}"))?;
        check.at = stage;
    }
    Ok(checks)
}

fn mode(execution: &DryRunArgs) -> ExecutionMode {
    if execution.dry_run { ExecutionMode::Plan } else { ExecutionMode::Execute }
}
