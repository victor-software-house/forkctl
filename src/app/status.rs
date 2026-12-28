use std::path::{Path, PathBuf};

use super::{App, check::ActivePatchRule};
use crate::{
    error::AppResult as Result,
    process,
    protocol::{
        BaseStatus, CheckSummary, DownstreamStatus, PatchSummary, StatusResult, UpstreamStatus,
    },
    state::ActivePatchState,
};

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
        let worktree = self.worktree_inventory()?;
        let active = self.read_active()?;
        let patches = self.patch_summaries(active.as_ref())?;
        Ok(StatusResult {
            repository: self.repo.display().to_string(),
            manifest: self.manifest_path.display().to_string(),
            current_branch: self.current_branch().ok(),
            downstream: DownstreamStatus(manifest.downstream.clone()),
            downstream_sha: self.downstream_sha().ok(),
            upstream: UpstreamStatus(manifest.upstream.clone()),
            base: BaseStatus(manifest.base.clone()),
            patches,
            active_patch: active,
            worktree,
            operation: self.read_operation()?,
            check,
        })
    }

    pub(super) fn patch_summaries(
        &self,
        active: Option<&ActivePatchState>,
    ) -> Result<Vec<PatchSummary>> {
        let manifest = self.manifest()?;
        let applied = series(self, "--applied");
        let unapplied = series(self, "--unapplied");
        Ok(manifest
            .patches
            .iter()
            .map(|patch| {
                let state = if applied.contains(&patch.name) {
                    "applied"
                } else if unapplied.contains(&patch.name) {
                    "unapplied"
                } else {
                    "missing"
                };
                PatchSummary::declared(
                    patch.name.clone(),
                    patch.layer,
                    state,
                    self.patch_commit(&patch.name).ok(),
                    active,
                )
            })
            .chain(manifest.disabled_patches.iter().map(|record| {
                PatchSummary::disabled(
                    record.patch.name.clone(),
                    record.patch.layer,
                    record.commit.clone(),
                )
            }))
            .collect())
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
