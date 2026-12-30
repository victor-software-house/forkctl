use bok::EnumStr;
use clap::{ArgGroup, Args, ValueEnum, ValueHint};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{CaptureSource, CheckEdit, ScopeEdit};
use crate::{
    cli::parse_required_text,
    completion::{patch_completer, ref_completer, remote_completer},
    manifest::{PatchLayer, PublishMode, RequiredText, Trailer},
};

#[derive(Debug, Clone, Default, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmptyArgs {}

#[derive(Args, Debug, Clone, Default, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InitArgs {
    /// Fetch-only upstream remote name.
    #[arg(long, help_heading = "Repository", add = remote_completer())]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_remote: Option<String>,
    /// Exact upstream repository URL.
    #[arg(short = 'u', long, help_heading = "Repository")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_url: Option<String>,
    /// Full upstream branch ref, such as refs/heads/main.
    #[arg(long, help_heading = "Repository")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_ref: Option<String>,
    /// Downstream publication remote name.
    #[arg(long, help_heading = "Repository", add = remote_completer())]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downstream_remote: Option<String>,
    /// Managed downstream branch name.
    #[arg(long, help_heading = "Repository")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downstream_branch: Option<String>,
    /// Default publish mode for this repository.
    #[arg(long, help_heading = "Repository", value_enum)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish: Option<PublishMode>,
    /// Initial full branch/tag ref or commit SHA.
    #[arg(short = 'b', long, help_heading = "Repository", add = ref_completer())]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Generated patch ledger path.
    #[arg(short = 'l', long, help_heading = "Documents", value_hint = ValueHint::FilePath)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger: Option<String>,
    /// Generated source-patch export directory.
    #[arg(short = 'e', long, help_heading = "Documents", value_hint = ValueHint::DirPath)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exports: Option<String>,
    /// Final tooling patch name.
    #[arg(short = 'k', long, help_heading = "Bookkeeping")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookkeeping_patch: Option<String>,
    /// Additional bookkeeping ownership scope; repeatable.
    #[arg(
        short = 'p',
        long = "bookkeeping-path",
        help_heading = "Bookkeeping",
        value_hint = ValueHint::AnyPath
    )]
    #[serde(default)]
    pub bookkeeping_scope: Vec<String>,
    /// Base-drift ownership glob allowed below the patch stack; repeatable.
    #[arg(short = 'a', long, help_heading = "Contracts")]
    #[serde(default)]
    pub allow_base: Vec<String>,
    /// Required repository text as PATH=TEXT; repeatable.
    #[arg(
        short = 'r',
        long,
        help_heading = "Contracts",
        value_parser = parse_required_text
    )]
    #[serde(default)]
    pub required_text: Vec<RequiredText>,
    /// Skip setting the GitHub repository's default branch during bootstrap.
    #[arg(long, help_heading = "GitHub")]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_set_default_branch: bool,
    /// Command whose trimmed first line of stdout supplies a GitHub token when
    /// `GITHUB_TOKEN` and `GH_TOKEN` are unset.
    #[arg(long, help_heading = "GitHub")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_token_cmd: Option<String>,
    /// Additional allowed GitHub Enterprise hostname.
    #[arg(long, help_heading = "GitHub")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_host: Option<String>,
}

impl InitArgs {
    pub(crate) fn is_bootstrap(&self) -> bool {
        self.upstream_remote.is_some()
            || self.upstream_url.is_some()
            || self.upstream_ref.is_some()
            || self.downstream_remote.is_some()
            || self.downstream_branch.is_some()
            || self.base.is_some()
            || self.ledger.is_some()
            || self.exports.is_some()
            || self.bookkeeping_patch.is_some()
            || !self.bookkeeping_scope.is_empty()
            || !self.allow_base.is_empty()
            || !self.required_text.is_empty()
            || self.publish.is_some()
    }
}

#[derive(
    Debug, Clone, Copy, Deserialize, EnumStr, Eq, JsonSchema, PartialEq, Serialize, ValueEnum,
)]
#[bok(rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckScope {
    Repository,
    Staged,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckArgs {
    pub scope: CheckScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchName {
    pub patch: String,
}

#[derive(Args, Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchTransitionArgs {
    /// Patch name.
    #[arg(id = "name", value_name = "NAME", add = patch_completer())]
    pub patch: String,
    /// Auditable operator reason for this transition.
    #[arg(short = 'r', long, help_heading = "Audit")]
    pub reason: String,
}

#[derive(Args, Debug, Clone, Default, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchEditArgs {
    /// Patch name; defaults to the active patch.
    #[arg(id = "name", value_name = "NAME", add = patch_completer())]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    /// Replacement patch layer.
    #[arg(short = 'l', long, value_enum, help_heading = "Patch metadata")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<PatchLayer>,
    /// Replacement downstream purpose.
    #[arg(short = 'p', long, help_heading = "Patch metadata")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Replacement upstream disposition.
    #[arg(short = 'u', long, help_heading = "Patch metadata")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_status: Option<String>,
    /// Objective condition for removing this patch.
    #[arg(short = 'd', long, help_heading = "Patch metadata")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_when: Option<String>,
    /// Replacement trailer list; an empty list removes every trailer.
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailers: Option<Vec<Trailer>>,
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ScopeEdit>,
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<CheckEdit>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PatchRefreshArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    pub capture: CaptureSource,
    /// Unapply patches above this one. Default is false: create a new top patch
    /// instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewrite_below: bool,
}

impl PatchRefreshArgs {
    pub(crate) fn new(patch: Option<String>, capture: CaptureSource) -> Self {
        Self {
            patch,
            capture,
            rewrite_below: false,
        }
    }
}

#[derive(Args, Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[command(group(
    ArgGroup::new("contract_change")
        .args(["clear", "allow_base", "required_text", "publish_mode"])
        .required(true)
        .multiple(true)
))]
#[serde(deny_unknown_fields)]
pub(crate) struct ContractEditArgs {
    /// Clear all existing contracts before adding the supplied values.
    #[arg(long, help_heading = "Contracts")]
    #[serde(default)]
    pub clear: bool,
    /// Add an allowed base-drift ownership glob; repeatable.
    #[arg(short = 'a', long, help_heading = "Contracts")]
    #[serde(default)]
    pub allow_base: Vec<String>,
    /// Add a required repository contract as PATH=TEXT; repeatable.
    #[arg(
        short = 'r',
        long,
        help_heading = "Contracts",
        value_parser = parse_required_text
    )]
    #[serde(default)]
    pub required_text: Vec<RequiredText>,
    /// Set the repository default publish mode.
    #[arg(long, help_heading = "Contracts", value_enum)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_mode: Option<PublishMode>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RebaseArgs {
    pub onto: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OperationAbortArgs {
    pub confirmed: bool,
}

#[derive(Args, Debug, Clone, Default, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublishArgs {
    /// Override the repository default for this invocation.
    #[arg(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PublishMode>,
    /// Promote an exact proposal to the downstream branch.
    #[arg(long, group = "publish_mode", help_heading = "Mode")]
    #[serde(default)]
    pub promote: bool,
    /// Proposal branch, tag, or URL used by --promote.
    #[arg(long, help_heading = "Mode")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    /// Persist this mode as the repository default, then publish unless
    /// --set-default is the only action.
    #[arg(long, value_enum, help_heading = "Mode")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_default: Option<PublishMode>,
    /// Command whose trimmed first line of stdout supplies a GitHub token when
    /// `GITHUB_TOKEN` and `GH_TOKEN` are unset.
    #[arg(long, help_heading = "GitHub")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_token_cmd: Option<String>,
    /// Additional allowed GitHub Enterprise hostname.
    #[arg(long, help_heading = "GitHub")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_host: Option<String>,
}
