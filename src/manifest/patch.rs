use std::collections::HashSet;

use anyhow::{Result, ensure};
use bok::EnumStr;
use clap::{Args, ValueEnum};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{scope_matches, valid_metadata, valid_patch_name, validate_scope};
use crate::cli::{parse_check, parse_trailer};

#[derive(
    Debug, Clone, Copy, Deserialize, EnumStr, Eq, JsonSchema, PartialEq, Serialize, ValueEnum,
)]
#[bok(rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub(crate) enum PatchLayer {
    Source,
    Tooling,
}

#[derive(Args, Debug, Clone, Deserialize, JsonSchema, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Patch {
    /// Unique patch name.
    pub name: String,
    /// Patch layer.
    #[arg(short = 'l', long, value_enum, help_heading = "Patch metadata")]
    pub layer: PatchLayer,
    /// Why this downstream patch exists.
    #[arg(short = 'p', long, help_heading = "Patch metadata")]
    pub purpose: String,
    /// Current upstream disposition.
    #[arg(short = 'u', long, help_heading = "Patch metadata")]
    pub upstream_status: String,
    /// Objective condition for removing this patch.
    #[arg(short = 'd', long, help_heading = "Patch metadata")]
    pub drop_when: String,
    /// Extra commit trailer as KEY=VALUE, such as
    /// `Co-authored-by=Name <email>`; repeatable, kept in order.
    #[arg(long = "trailer", help_heading = "Patch metadata", value_parser = parse_trailer)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trailers: Vec<Trailer>,
    /// Persistent ownership glob; repeatable.
    #[arg(short = 's', long, required = true, help_heading = "Ownership")]
    pub scope: Vec<String>,
    /// Declared check as NAME=COMMAND, where {files} expands to the checked
    /// files; repeatable.
    #[arg(short = 'C', long = "check", help_heading = "Checks", value_parser = parse_check)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Check>,
}

/// The trailer keys forkctl writes from a patch's own metadata.
const MANAGED_TRAILER_KEYS: [&str; 3] = ["Downstream-Reason", "Upstream-Status", "Drop-When"];

/// One extra `Key: value` trailer of a patch commit, such as `Co-authored-by`.
///
/// A key may repeat with different values to credit several co-authors.
#[derive(Debug, Clone, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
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
#[derive(Debug, Clone, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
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
#[derive(Debug, Clone, Copy, Default, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CheckStage {
    /// The complete applied stack, in a disposable clone with no origin remote.
    #[default]
    Stack,
    /// The declaring patch's own commit, in a disposable clone with no origin
    /// remote.
    Patch,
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
        [self.name.clone(), String::new()]
            .into_iter()
            .chain(
                self.managed_trailers()
                    .into_iter()
                    .chain(
                        self.trailers
                            .iter()
                            .map(|trailer| (trailer.key.as_str(), trailer.text.as_str())),
                    )
                    .map(|(key, value)| format!("{key}: {value}")),
            )
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A Git trailer token: ASCII letters, digits, and hyphens, starting with a
/// letter.
fn valid_trailer_key(value: &str) -> bool {
    value.starts_with(|first: char| first.is_ascii_alphabetic())
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}
