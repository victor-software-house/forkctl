use std::path::{Path, PathBuf};

use super::App;
use super::check::ActivePatchRule;
use crate::error::AppResult as Result;
use crate::process;
use crate::protocol::{CheckSummary, PatchSummary, StatusResult};

impl App {
    pub(crate) fn status(&mut self) -> Result<StatusResult> {
        if self.manifest.is_none() && self.read_operation()?.is_some() {
            self.load_operation_manifest()?;
        }
        let manifest = self.manifest()?;
        let check = match self.check_repository(ActivePatchRule::Forbid) {
            Ok(_) => CheckSummary {
                ok: true,
                message: None,
            },
            Err(error) => CheckSummary {
                ok: false,
                message: Some(format!("{error:#}")),
            },
        };
        let inventory = self.worktree_inventory()?;
        let active = self.read_active()?;
        let applied = series(self, "--applied");
        let unapplied = series(self, "--unapplied");
        let patches = manifest
            .patches
            .iter()
            .map(|patch| PatchSummary {
                name: patch.name.clone(),
                layer: patch.layer,
                state: if applied.contains(&patch.name) {
                    "applied".into()
                } else if unapplied.contains(&patch.name) {
                    "unapplied".into()
                } else {
                    "missing".into()
                },
                commit: self.patch_commit(&patch.name).ok(),
                active: active
                    .as_ref()
                    .is_some_and(|value| value.name() == patch.name),
            })
            .chain(manifest.disabled_patches.iter().map(|record| PatchSummary {
                name: record.patch.name.clone(),
                layer: record.patch.layer,
                state: "disabled".into(),
                commit: Some(record.commit.clone()),
                active: false,
            }))
            .collect();
        Ok(StatusResult {
            repository: self.repo.display().to_string(),
            manifest: self.manifest_path.display().to_string(),
            current_branch: self.current_branch().ok(),
            declared_branch: manifest.downstream.branch.clone(),
            publish_mode: manifest.downstream.publish,
            downstream_remote: manifest.downstream.remote.clone(),
            downstream_sha: self.downstream_sha().ok(),
            upstream_remote: manifest.upstream.remote.clone(),
            upstream_fetch_ref: manifest.upstream.fetch_ref.clone(),
            selected_target: manifest.base.target.selector.clone(),
            canonical_base: manifest.base.canonical.clone(),
            stack_base: manifest.base.stack.clone(),
            patches,
            active_patch: active,
            staged: inventory.staged,
            unstaged: inventory.unstaged,
            untracked: inventory.untracked,
            operation: self.read_operation()?,
            check,
        })
    }
}

pub(super) fn series(app: &App, state: &str) -> Vec<String> {
    process::capture(&app.repo, "stg", ["series", state, "--no-prefix"]).map_or_default(|value| {
        value
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    })
}

pub(super) fn display_paths(repo: &Path, paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| {
            path.strip_prefix(repo)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}
