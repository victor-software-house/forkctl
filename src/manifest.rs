use std::collections::HashSet;
use std::fmt;
use std::path::{Component, Path};

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use globset::GlobBuilder;
use serde::{Deserialize, Serialize};

/// The manifest and Git-private state schema this forkctl reads and writes.
pub(crate) const SCHEMA: u32 = 2;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub schema: u32,
    pub downstream: Downstream,
    pub upstream: Upstream,
    pub base: Base,
    pub documents: Documents,
    pub bookkeeping_patch: String,
    pub patches: Vec<Patch>,
    #[serde(default)]
    pub disabled_patches: Vec<DisabledPatch>,
    #[serde(default)]
    pub history: Vec<HistoryEvent>,
    #[serde(default)]
    pub contracts: Contracts,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Downstream {
    pub remote: String,
    pub branch: String,
    pub recovery_tag_prefix: String,
    /// How `publish` moves this branch when no CLI flag is given.
    #[serde(default, skip_serializing_if = "skip_rewrite_mode")]
    pub publish: PublishMode,
}

/// How a repository publishes the managed downstream branch.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    Deserialize,
    Eq,
    PartialEq,
    schemars::JsonSchema,
    Serialize,
    ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PublishMode {
    /// Exact-lease rewrite of the downstream ref. Recovery tags keep the
    /// overwritten tip.
    #[default]
    Rewrite,
    /// Keep the previous tip as an ancestor and fast-forward. `git log` stays a
    /// line.
    Append,
    /// Open a proposal of the net tree. `publish --promote` later moves the
    /// lease.
    Propose,
}

impl PublishMode {
    pub(crate) fn is_rewrite(self) -> bool {
        matches!(self, Self::Rewrite)
    }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes skip_serializing_if arguments by reference"
)]
fn skip_rewrite_mode(mode: &PublishMode) -> bool {
    mode.is_rewrite()
}

impl fmt::Display for PublishMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Rewrite => "rewrite",
            Self::Append => "append",
            Self::Propose => "propose",
        })
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Upstream {
    pub remote: String,
    pub url: String,
    pub fetch_ref: String,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Base {
    pub target: BaseTarget,
    pub canonical: String,
    pub stack: String,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Documents {
    pub ledger: String,
    pub exports: String,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BaseTarget {
    #[serde(rename = "type")]
    pub form: TargetForm,
    pub selector: String,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_object: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Eq, PartialEq, schemars::JsonSchema, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TargetForm {
    Commit,
    Branch,
    Tag,
}

#[derive(
    Debug, Clone, Copy, Deserialize, Eq, PartialEq, schemars::JsonSchema, Serialize, ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PatchLayer {
    Source,
    Tooling,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Patch {
    pub name: String,
    pub layer: PatchLayer,
    pub purpose: String,
    pub upstream_status: String,
    pub drop_when: String,
    /// Extra commit trailers, written after `Drop-When` in this order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trailers: Vec<Trailer>,
    pub scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
}

/// The trailer keys forkctl writes from a patch's own metadata.
pub(crate) const MANAGED_TRAILER_KEYS: [&str; 3] =
    ["Downstream-Reason", "Upstream-Status", "Drop-When"];

/// One extra `Key: value` trailer of a patch commit, such as `Co-authored-by`.
///
/// A key may repeat with different values to credit several co-authors.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Trailer {
    pub key: String,
    #[serde(rename = "value")]
    pub text: String,
}

/// One command that must succeed for the declaring patch to still hold.
///
/// `glob` defaults to the declaring patch's scope and may reach anywhere in the
/// repository: the drift that breaks a long-lived fork is upstream introducing
/// cases the patch never covered, in files the patch does not own. Scope
/// governs what a patch may modify, never what it may check.
#[derive(Debug, Clone, Deserialize, Eq, Hash, PartialEq, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Check {
    pub name: String,
    pub run: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub glob: Vec<String>,
    #[serde(default)]
    pub at: CheckStage,
}

/// Which applied tree a check observes.
#[derive(
    Debug, Clone, Copy, Default, Deserialize, Eq, Hash, PartialEq, schemars::JsonSchema, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckStage {
    /// The complete applied stack, in a disposable clone with no origin remote.
    #[default]
    Stack,
    /// The declaring patch's own commit, in a disposable clone with no origin
    /// remote.
    Patch,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
// ast-grep-ignore: serde-buffered-input -- TODO(FRK-045)
pub(crate) enum HistoryEvent {
    Rebase {
        target: BaseTarget,
        recovery: RecoveryEvidence,
        dropped: Vec<DroppedPatch>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        path_changes: Vec<ReplayPathChange>,
    },
    PatchRemoved {
        record: DisabledPatch,
    },
    PatchEnabled {
        record: DisabledPatch,
        recovery: RecoveryEvidence,
    },
}

/// A surviving patch whose touched paths changed across replay.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReplayPathChange {
    pub patch: String,
    pub commit: String,
    pub lost_paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecoveryEvidence {
    pub tag: String,
    pub tag_object: String,
    pub old_base: String,
    pub old_tip: String,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DroppedPatch {
    pub patch: Patch,
    pub commit: String,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DisabledPatch {
    pub patch: Patch,
    pub commit: String,
    pub position: usize,
    pub reason: String,
    pub recovery: RecoveryEvidence,
}

#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Contracts {
    pub allow_base: Vec<String>,
    pub required_text: Vec<RequiredText>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RequiredText {
    pub path: String,
    pub contains: String,
}

impl Manifest {
    pub(crate) fn recovery_evidence(&self) -> Vec<&RecoveryEvidence> {
        let mut recoveries: Vec<_> = self.disabled_patches.iter().map(|r| &r.recovery).collect();
        for event in &self.history {
            match event {
                HistoryEvent::Rebase {
                    target: _,
                    recovery,
                    dropped: _,
                    path_changes: _,
                } => recoveries.push(recovery),
                HistoryEvent::PatchRemoved { record } => recoveries.push(&record.recovery),
                HistoryEvent::PatchEnabled { record, recovery } => {
                    recoveries.extend([&record.recovery, recovery]);
                }
            }
        }
        recoveries
    }

    pub(crate) fn validate(&self, repo: &Path, manifest_path: &Path) -> Result<()> {
        self.validate_identity()?;
        self.validate_patches()?;
        self.validate_disabled_patches()?;
        self.validate_bookkeeping(repo, manifest_path)?;
        self.validate_history()?;
        self.validate_contracts(repo)?;
        Ok(())
    }

    fn validate_identity(&self) -> Result<()> {
        ensure!(
            self.schema == SCHEMA,
            "unsupported manifest schema: {}",
            self.schema
        );
        for (label, value) in [
            ("downstream remote", self.downstream.remote.as_str()),
            ("downstream branch", self.downstream.branch.as_str()),
            (
                "recovery tag prefix",
                self.downstream.recovery_tag_prefix.as_str(),
            ),
            ("upstream remote", self.upstream.remote.as_str()),
            ("upstream URL", self.upstream.url.as_str()),
            ("upstream fetch ref", self.upstream.fetch_ref.as_str()),
            ("ledger", self.documents.ledger.as_str()),
            ("exports directory", self.documents.exports.as_str()),
            ("bookkeeping patch", self.bookkeeping_patch.as_str()),
        ] {
            ensure!(!value.trim().is_empty(), "{label} is required");
        }
        ensure!(
            self.upstream.fetch_ref.starts_with("refs/heads/"),
            "upstream fetch_ref must be a full branch ref"
        );
        ensure!(
            !self.downstream.recovery_tag_prefix.starts_with("refs/")
                && !self.downstream.recovery_tag_prefix.ends_with('/'),
            "recovery_tag_prefix must be a tag-name prefix without refs/tags"
        );
        for (label, value) in [
            ("canonical base", self.base.canonical.as_str()),
            ("stack base", self.base.stack.as_str()),
        ] {
            ensure!(is_full_sha(value), "{label} must be a full commit SHA");
        }
        self.base.target.validate()?;
        ensure!(
            self.base.target.commit == self.base.stack,
            "base target commit must equal stack base"
        );
        validate_repo_path_text(&self.documents.ledger)?;
        validate_repo_path_text(&self.documents.exports)?;
        Ok(())
    }

    fn validate_patches(&self) -> Result<()> {
        ensure!(!self.patches.is_empty(), "at least one patch is required");
        let mut names = HashSet::new();
        let mut seen_tooling = false;
        for patch in &self.patches {
            patch.validate()?;
            ensure!(
                names.insert(&patch.name),
                "duplicate patch name: {}",
                patch.name
            );
            match patch.layer {
                PatchLayer::Source => ensure!(
                    !seen_tooling,
                    "source patch {} appears after tooling",
                    patch.name
                ),
                PatchLayer::Tooling => seen_tooling = true,
            }
        }
        Ok(())
    }

    fn validate_disabled_patches(&self) -> Result<()> {
        let active = self
            .patches
            .iter()
            .map(|patch| patch.name.as_str())
            .collect::<HashSet<_>>();
        let mut disabled = HashSet::new();
        for record in &self.disabled_patches {
            record.patch.validate()?;
            ensure!(
                disabled.insert(record.patch.name.as_str()),
                "duplicate disabled patch: {}",
                record.patch.name
            );
            ensure!(
                !active.contains(record.patch.name.as_str()),
                "patch cannot be active and disabled: {}",
                record.patch.name
            );
            ensure!(
                is_full_sha(&record.commit),
                "disabled patch commit must be a full SHA"
            );
            ensure!(
                !record.reason.trim().is_empty(),
                "disabled patch reason is required"
            );
            record
                .recovery
                .validate(&self.downstream.recovery_tag_prefix)?;
        }
        Ok(())
    }

    fn validate_bookkeeping(&self, repo: &Path, manifest_path: &Path) -> Result<()> {
        let manifest_relative = manifest_path.strip_prefix(repo)?.to_string_lossy();
        validate_repo_path(repo, &manifest_relative)?;
        validate_repo_path(repo, &self.documents.ledger)?;
        validate_repo_path(repo, &self.documents.exports)?;
        let bookkeeping = self
            .patches
            .last()
            .context("manifest declares no patches")?;
        ensure!(
            bookkeeping.name == self.bookkeeping_patch,
            "bookkeeping patch {} must be final",
            self.bookkeeping_patch
        );
        ensure!(
            bookkeeping.layer == PatchLayer::Tooling,
            "bookkeeping patch must be tooling"
        );
        for (label, path) in [
            ("ledger", self.documents.ledger.as_str()),
            ("manifest", manifest_relative.as_ref()),
        ] {
            ensure!(
                bookkeeping.owns(path),
                "bookkeeping patch must own {label} {path}"
            );
        }
        for export in self.source_exports() {
            ensure!(
                bookkeeping.owns(&export.path),
                "bookkeeping patch must own export {}",
                export.path
            );
            ensure!(
                export.path != manifest_relative && export.path != self.documents.ledger,
                "export collides with manifest or ledger: {}",
                export.path
            );
            ensure!(
                !self
                    .contracts
                    .required_text
                    .iter()
                    .any(|required| required.path == export.path),
                "export collides with required contract: {}",
                export.path
            );
            for owner in self
                .patches
                .iter()
                .filter(|candidate| candidate.name != self.bookkeeping_patch)
            {
                ensure!(
                    !owner.owns(&export.path),
                    "export {} overlaps patch {}",
                    export.path,
                    owner.name
                );
            }
        }
        Ok(())
    }

    fn validate_history(&self) -> Result<()> {
        let mut identities = HashSet::new();
        for event in &self.history {
            match event {
                HistoryEvent::Rebase {
                    target,
                    recovery,
                    dropped,
                    path_changes,
                } => {
                    target.validate()?;
                    recovery.validate(&self.downstream.recovery_tag_prefix)?;
                    ensure!(
                        !dropped.is_empty() || !path_changes.is_empty(),
                        "rebase history must contain dropped patches or replay path changes"
                    );
                    for item in dropped {
                        item.patch.validate()?;
                        ensure!(
                            is_full_sha(&item.commit),
                            "history commit must be a full SHA"
                        );
                        ensure!(
                            identities.insert((item.patch.name.as_str(), item.commit.as_str())),
                            "duplicate history event for {} at {}",
                            item.patch.name,
                            item.commit
                        );
                    }
                    for item in path_changes {
                        ensure!(
                            valid_patch_name(&item.patch),
                            "invalid replayed patch name: {:?}",
                            item.patch
                        );
                        ensure!(
                            is_full_sha(&item.commit),
                            "replayed patch history commit must be a full SHA"
                        );
                        ensure!(
                            !item.lost_paths.is_empty(),
                            "replayed patch {} must record lost paths",
                            item.patch
                        );
                        for path in &item.lost_paths {
                            validate_repo_path_text(path)?;
                        }
                        ensure!(
                            identities.insert((item.patch.as_str(), item.commit.as_str())),
                            "duplicate history event for {} at {}",
                            item.patch,
                            item.commit
                        );
                    }
                }
                HistoryEvent::PatchRemoved { record } => {
                    record.patch.validate()?;
                    record
                        .recovery
                        .validate(&self.downstream.recovery_tag_prefix)?;
                    ensure!(
                        is_full_sha(&record.commit),
                        "history commit must be a full SHA"
                    );
                    ensure!(
                        !record.reason.trim().is_empty(),
                        "history reason is required"
                    );
                    ensure!(
                        identities.insert((record.patch.name.as_str(), record.commit.as_str())),
                        "duplicate history event for {} at {}",
                        record.patch.name,
                        record.commit
                    );
                }
                HistoryEvent::PatchEnabled { record, recovery } => {
                    record.patch.validate()?;
                    record
                        .recovery
                        .validate(&self.downstream.recovery_tag_prefix)?;
                    recovery.validate(&self.downstream.recovery_tag_prefix)?;
                    ensure!(
                        is_full_sha(&record.commit),
                        "history commit must be a full SHA"
                    );
                }
            }
        }
        Ok(())
    }

    fn validate_contracts(&self, repo: &Path) -> Result<()> {
        for pattern in &self.contracts.allow_base {
            validate_scope(pattern)?;
        }
        for required in &self.contracts.required_text {
            validate_repo_path(repo, &required.path)?;
            ensure!(
                valid_metadata(&required.contains),
                "invalid required text for {}",
                required.path
            );
        }
        Ok(())
    }

    pub(crate) fn patch_names(&self) -> Vec<String> {
        self.patches
            .iter()
            .map(|patch| patch.name.clone())
            .collect()
    }

    pub(crate) fn patch(&self, name: &str) -> Option<&Patch> {
        self.patches.iter().find(|patch| patch.name == name)
    }

    pub(crate) fn check_count(&self) -> usize {
        self.patches.iter().map(|patch| patch.checks.len()).sum()
    }

    pub(crate) fn insertion_index(&self, patch: &Patch) -> usize {
        if patch.name == self.bookkeeping_patch {
            return self.patches.len();
        }
        match patch.layer {
            PatchLayer::Source => self
                .patches
                .iter()
                .position(|patch| patch.layer == PatchLayer::Tooling)
                .unwrap_or(self.patches.len()),
            PatchLayer::Tooling => self.patches.len() - 1,
        }
    }

    pub(crate) fn export_path(&self, index: usize, patch: &Patch) -> Option<String> {
        (patch.layer == PatchLayer::Source).then(|| {
            format!(
                "{}/{:04}-{}.patch",
                self.documents.exports.trim_end_matches('/'),
                index + 1,
                patch.name
            )
        })
    }

    pub(crate) fn source_exports(&self) -> Vec<SourceExport<'_>> {
        self.patches
            .iter()
            .enumerate()
            .filter_map(|(index, patch)| {
                self.export_path(index, patch)
                    .map(|path| SourceExport { patch, path })
            })
            .collect()
    }
}

pub(crate) struct SourceExport<'a> {
    pub patch: &'a Patch,
    pub path: String,
}

impl BaseTarget {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            is_full_sha(&self.commit),
            "target commit must be a full SHA"
        );
        match self.form {
            TargetForm::Commit => {
                ensure!(
                    self.selector == self.commit,
                    "commit selector must equal target commit"
                );
                ensure!(
                    self.tag_object.is_none(),
                    "commit target cannot have tag_object"
                );
            }
            TargetForm::Branch => {
                ensure!(
                    self.selector.starts_with("refs/heads/"),
                    "branch selector must be a full refs/heads ref"
                );
                ensure!(
                    self.tag_object.is_none(),
                    "branch target cannot have tag_object"
                );
            }
            TargetForm::Tag => {
                ensure!(
                    self.selector.starts_with("refs/tags/"),
                    "tag selector must be a full refs/tags ref"
                );
                if let Some(object) = &self.tag_object {
                    ensure!(is_full_sha(object), "tag_object must be a full object ID");
                }
            }
        }
        Ok(())
    }
}

impl Patch {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            valid_patch_name(&self.name),
            "invalid patch name: {:?}",
            self.name
        );
        for (label, value) in [
            ("purpose", self.purpose.as_str()),
            ("upstream_status", self.upstream_status.as_str()),
            ("drop_when", self.drop_when.as_str()),
        ] {
            ensure!(
                valid_metadata(value),
                "invalid {label} for patch {}",
                self.name
            );
        }
        ensure!(
            !self.scope.is_empty(),
            "patch {} must declare scope",
            self.name
        );
        let mut scope = HashSet::new();
        for pattern in &self.scope {
            validate_scope(pattern)?;
            ensure!(
                scope.insert(pattern),
                "duplicate scope {pattern} in patch {}",
                self.name
            );
        }
        self.validate_checks()?;
        self.validate_trailers()?;
        Ok(())
    }

    fn validate_trailers(&self) -> Result<()> {
        let mut pairs = HashSet::new();
        for trailer in &self.trailers {
            ensure!(
                valid_trailer_key(&trailer.key),
                "invalid trailer key in patch {}: {:?}; use ASCII letters, digits, and hyphens, starting with a letter",
                self.name,
                trailer.key
            );
            ensure!(
                !MANAGED_TRAILER_KEYS
                    .iter()
                    .any(|managed| managed.eq_ignore_ascii_case(&trailer.key)),
                "trailer {} in patch {} is written from the patch metadata",
                trailer.key,
                self.name
            );
            ensure!(
                valid_metadata(&trailer.text),
                "trailer {} in patch {} must declare a one-line value",
                trailer.key,
                self.name
            );
            ensure!(
                pairs.insert((trailer.key.to_ascii_lowercase(), trailer.text.as_str())),
                "duplicate trailer {}: {} in patch {}",
                trailer.key,
                trailer.text,
                self.name
            );
        }
        Ok(())
    }

    fn validate_checks(&self) -> Result<()> {
        let mut names = HashSet::new();
        for check in &self.checks {
            ensure!(
                valid_patch_name(&check.name),
                "invalid check name in patch {}: {:?}",
                self.name,
                check.name
            );
            ensure!(
                names.insert(&check.name),
                "duplicate check {} in patch {}",
                check.name,
                self.name
            );
            ensure!(
                valid_metadata(&check.run),
                "check {} in patch {} must declare one command line",
                check.name,
                self.name
            );
            let mut globs = HashSet::new();
            for pattern in &check.glob {
                validate_scope(pattern)?;
                ensure!(
                    globs.insert(pattern),
                    "duplicate glob {pattern} in check {} of patch {}",
                    check.name,
                    self.name
                );
            }
        }
        Ok(())
    }

    /// Files a check observes: its own globs, or the declaring patch's scope by
    /// default.
    pub(crate) fn check_globs<'a>(&'a self, check: &'a Check) -> &'a [String] {
        if check.glob.is_empty() { &self.scope } else { &check.glob }
    }

    pub(crate) fn owns(&self, path: &str) -> bool {
        self.scope
            .iter()
            .any(|pattern| scope_matches(pattern, path))
    }

    /// The managed trailers, each key with the value its commit must carry.
    pub(crate) fn managed_trailers(&self) -> [(&'static str, &str); 3] {
        let [reason, status, drop] = MANAGED_TRAILER_KEYS;
        [
            (reason, self.purpose.as_str()),
            (status, self.upstream_status.as_str()),
            (drop, self.drop_when.as_str()),
        ]
    }

    /// Each declared trailer key, in first-declared order and spelling, with
    /// its values in manifest order.
    ///
    /// Keys are grouped without regard to ASCII case, as Git matches them.
    pub(crate) fn grouped_trailers(&self) -> Vec<(&str, Vec<&str>)> {
        let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
        for trailer in &self.trailers {
            if let Some((_, values)) = groups
                .iter_mut()
                .find(|(key, _)| key.eq_ignore_ascii_case(&trailer.key))
            {
                values.push(&trailer.text);
            } else {
                groups.push((&trailer.key, vec![&trailer.text]));
            }
        }
        groups
    }

    pub(crate) fn message(&self) -> String {
        let trailers = self
            .managed_trailers()
            .into_iter()
            .chain(
                self.trailers
                    .iter()
                    .map(|trailer| (trailer.key.as_str(), trailer.text.as_str())),
            )
            .map(|(key, value)| format!("{key}: {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        format!("{}\n\n{trailers}", self.name)
    }
}

impl RecoveryEvidence {
    fn validate(&self, prefix: &str) -> Result<()> {
        ensure!(
            self.tag.starts_with(&format!("{prefix}/")),
            "history recovery tag {} is outside prefix {prefix}",
            self.tag
        );
        for (label, value) in [
            ("recovery tag object", self.tag_object.as_str()),
            ("history old base", self.old_base.as_str()),
            ("history old tip", self.old_tip.as_str()),
        ] {
            ensure!(is_full_sha(value), "{label} must be a full SHA");
        }
        Ok(())
    }
}

pub(crate) fn is_full_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_patch_name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && !value.contains(['/', '\\'])
        && !value.chars().any(char::is_whitespace)
}

/// A Git trailer token: ASCII letters, digits, and hyphens, starting with a
/// letter.
fn valid_trailer_key(value: &str) -> bool {
    value.starts_with(|first: char| first.is_ascii_alphabetic())
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

fn valid_metadata(value: &str) -> bool {
    !value.trim().is_empty() && value.trim() == value && !value.contains(['\n', '\r'])
}

fn validate_scope(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && !value.starts_with('/') && !value.split('/').any(|part| part == ".."),
        "invalid repository scope: {value}"
    );
    build_glob(value)?;
    Ok(())
}

fn validate_repo_path_text(value: &str) -> Result<()> {
    let path = Path::new(value);
    ensure!(
        !path.is_absolute()
            && path
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
        "path must be repository-relative: {value}"
    );
    Ok(())
}

fn validate_repo_path(repo: &Path, value: &str) -> Result<()> {
    validate_repo_path_text(value)?;
    ensure!(
        repo.join(value).starts_with(repo),
        "path escapes repository: {value}"
    );
    Ok(())
}

pub(crate) fn scope_matches(pattern: &str, path: &str) -> bool {
    build_glob(pattern).is_ok_and(|glob| glob.compile_matcher().is_match(path))
}

fn build_glob(pattern: &str) -> Result<globset::Glob, globset::Error> {
    GlobBuilder::new(pattern).literal_separator(true).build()
}

#[cfg(test)]
// ast-grep-ignore: inline-test-module -- TODO(FRK-045)
mod tests {
    use indoc::indoc;
    use rstest::rstest;

    use super::*;

    fn manifest() -> Manifest {
        let commit = "0".repeat(40);
        Manifest {
            schema: SCHEMA,
            downstream: Downstream {
                remote: "origin".into(),
                branch: "main".into(),
                recovery_tag_prefix: "forkctl/recovery".into(),
                publish: PublishMode::Rewrite,
            },
            upstream: Upstream {
                remote: "upstream".into(),
                url: "https://example.com/upstream.git".into(),
                fetch_ref: "refs/heads/main".into(),
            },
            base: Base {
                target: BaseTarget {
                    form: TargetForm::Commit,
                    selector: commit.clone(),
                    commit: commit.clone(),
                    tag_object: None,
                },
                canonical: commit.clone(),
                stack: commit,
            },
            documents: Documents {
                ledger: "PATCHES.md".into(),
                exports: "patches/downstream".into(),
            },
            bookkeeping_patch: "fork-tooling".into(),
            patches: vec![Patch {
                name: "fork-tooling".into(),
                layer: PatchLayer::Tooling,
                purpose: "Own downstream tooling.".into(),
                upstream_status: "downstream-only".into(),
                drop_when: "The fork is retired.".into(),
                trailers: Vec::new(),
                scope: vec![
                    "fork.yaml".into(),
                    "PATCHES.md".into(),
                    "patches/downstream/**".into(),
                ],
                checks: Vec::new(),
            }],
            disabled_patches: Vec::new(),
            history: Vec::new(),
            contracts: Contracts::default(),
        }
    }

    #[test]
    fn accepts_tooling_only_stack() {
        let repo = Path::new("/repo");
        manifest().validate(repo, &repo.join("fork.yaml")).unwrap();
    }

    #[test]
    fn source_exports_are_deterministic() {
        let mut value = manifest();
        value.patches.insert(0, source_patch());
        assert_eq!(
            value.source_exports()[0].path,
            "patches/downstream/0001-source.patch"
        );
    }

    #[test]
    fn glob_scope_distinguishes_segments() {
        assert!(scope_matches("src/**", "src/app/mod.rs"));
        assert!(!scope_matches("src/*.rs", "src/app/mod.rs"));
        assert!(scope_matches("src/*.rs", "src/lib.rs"));
    }

    #[test]
    fn rejects_source_after_tooling() {
        let repo = Path::new("/repo");
        let mut value = manifest();
        value.patches.push(source_patch());
        let error = value.validate(repo, &repo.join("fork.yaml")).unwrap_err();
        assert!(
            error.to_string().contains("appears after tooling"),
            "{error}"
        );
    }

    fn source_patch() -> Patch {
        Patch {
            name: "source".into(),
            layer: PatchLayer::Source,
            purpose: "Change source.".into(),
            upstream_status: "not-submitted".into(),
            drop_when: "Upstream changes.".into(),
            trailers: Vec::new(),
            scope: vec!["src/**".into()],
            checks: Vec::new(),
        }
    }

    fn trailer(key: &str, text: &str) -> Trailer {
        Trailer {
            key: key.into(),
            text: text.into(),
        }
    }

    #[test]
    fn message_appends_trailers_after_drop_when() {
        let mut patch = source_patch();
        let managed = [
            "source",
            "",
            "Downstream-Reason: Change source.",
            "Upstream-Status: not-submitted",
            "Drop-When: Upstream changes.",
        ];
        assert_eq!(patch.message().lines().collect::<Vec<_>>(), managed);
        assert!(!patch.message().ends_with('\n'));
        patch.trailers = vec![
            trailer("Co-authored-by", "Ada <ada@example.com>"),
            trailer("Reviewed-by", "Grace <grace@example.com>"),
            trailer("Co-authored-by", "Linus <linus@example.com>"),
        ];
        patch.validate().unwrap();
        assert_eq!(
            patch.message().lines().collect::<Vec<_>>(),
            [
                managed.as_slice(),
                &[
                    "Co-authored-by: Ada <ada@example.com>",
                    "Reviewed-by: Grace <grace@example.com>",
                    "Co-authored-by: Linus <linus@example.com>",
                ],
            ]
            .concat()
        );
        assert_eq!(
            patch.grouped_trailers(),
            [
                (
                    "Co-authored-by",
                    vec!["Ada <ada@example.com>", "Linus <linus@example.com>"]
                ),
                ("Reviewed-by", vec!["Grace <grace@example.com>"]),
            ]
        );
    }

    const ADA: &str = "Ada <ada@example.com>";
    const MULTILINE_AUTHOR: &str = indoc! {"
        Ada
        Grace
    "};

    #[rstest]
    #[case::managed_drop_when(&[("drop-when", "never")], "written from the patch metadata")]
    #[case::managed_downstream_reason(&[("DOWNSTREAM-REASON", "other")], "written from the patch metadata")]
    #[case::managed_upstream_status(&[("Upstream-Status", "submitted")], "written from the patch metadata")]
    #[case::space_in_key(&[("Co authored by", ADA)], "invalid trailer key")]
    #[case::colon_in_key(&[("Co-authored-by:", ADA)], "invalid trailer key")]
    #[case::digit_prefix_key(&[("1-author", ADA)], "invalid trailer key")]
    #[case::hyphen_prefix_key(&[("-author", ADA)], "invalid trailer key")]
    #[case::empty_key(&[("", ADA)], "invalid trailer key")]
    #[case::empty_text(&[("Co-authored-by", "")], "must declare a one-line value")]
    #[case::whitespace_text(&[("Co-authored-by", " ")], "must declare a one-line value")]
    #[case::multiline_text(&[("Co-authored-by", MULTILINE_AUTHOR)], "must declare a one-line value")]
    #[case::exact_duplicate(&[("Co-authored-by", ADA), ("Co-authored-by", ADA)], "duplicate trailer")]
    #[case::case_insensitive_duplicate(&[("Co-authored-by", ADA), ("co-authored-by", ADA)], "duplicate trailer")]
    fn rejects_invalid_trailers(#[case] entries: &[(&str, &str)], #[case] expected: &str) {
        let mut patch = source_patch();
        patch.trailers = entries
            .iter()
            .map(|(key, text)| trailer(key, text))
            .collect();
        let error = patch.validate().unwrap_err();
        assert!(
            error.to_string().contains(expected),
            "expected {expected:?} for {entries:?}, got {error}"
        );
    }

    #[test]
    fn accepts_distinct_repeated_trailer_keys() {
        let mut patch = source_patch();
        patch.trailers = vec![
            trailer("Co-authored-by", ADA),
            trailer("Co-authored-by", "Grace <grace@example.com>"),
        ];
        patch.validate().unwrap();
    }
}
