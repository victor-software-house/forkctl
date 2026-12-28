use std::{
    env,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use clap::ValueEnum;
use clap_complete::{CompletionCandidate, engine::ArgValueCompleter};

use crate::{
    manifest_codec::ManifestFormat,
    process::{capture, command},
    state::ActivePatchState,
};

pub(crate) fn patch_completer() -> ArgValueCompleter {
    ArgValueCompleter::new(patch_candidates)
}

pub(crate) fn ref_completer() -> ArgValueCompleter {
    ArgValueCompleter::new(ref_candidates)
}

pub(crate) fn remote_completer() -> ArgValueCompleter {
    ArgValueCompleter::new(remote_candidates)
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum CompletionSubject {
    Patch,
    Ref,
    Remote,
}

pub(crate) fn candidate_lines(subject: CompletionSubject) -> Vec<String> {
    let values = match subject {
        CompletionSubject::Patch => patch_candidates(OsStr::new("")),
        CompletionSubject::Ref => ref_candidates(OsStr::new("")),
        CompletionSubject::Remote => remote_candidates(OsStr::new("")),
    };
    values
        .into_iter()
        .map(|candidate| {
            let value = candidate.get_value().to_string_lossy().into_owned();
            candidate
                .get_help()
                .map_or_else(|| value.clone(), |help| format!("{value}\t{help}"))
        })
        .collect()
}

fn load_patch_names() -> Option<Vec<String>> {
    let (repo, manifest_path) = repository_and_manifest()?;
    let bytes = fs::read(&manifest_path).ok()?;
    let format = ManifestFormat::from_path(&manifest_path).ok()?;
    let manifest = format.parse(&bytes, &manifest_path).ok()?;
    let mut values = manifest.patch_names();
    values.extend(
        manifest
            .disabled_patches
            .iter()
            .map(|record| record.patch.name.clone()),
    );
    let active = git_private(&repo, "forkctl/active.json")
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<ActivePatchState>(&bytes).ok())
        .map(|active| active.name().to_owned());
    if let Some(active) = active
        && !values.contains(&active)
    {
        values.push(active);
    }
    Some(values)
}

fn patch_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    let prefix = current.to_string_lossy();
    load_patch_names().map_or_default(|values| candidates(values, &prefix))
}

fn git_line_candidates(current: &OsStr, args: &[&str]) -> Vec<CompletionCandidate> {
    let prefix = current.to_string_lossy();
    env::current_dir()
        .ok()
        .and_then(|cwd| capture(&cwd, "git", args).ok())
        .map_or_default(|output| candidates(output.lines().map(str::to_owned), &prefix))
}

fn ref_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    git_line_candidates(
        current,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/tags",
        ],
    )
}

fn remote_candidates(current: &OsStr) -> Vec<CompletionCandidate> {
    git_line_candidates(current, &["remote"])
}

fn candidates(values: impl IntoIterator<Item = String>, prefix: &str) -> Vec<CompletionCandidate> {
    values
        .into_iter()
        .filter(|value| value.starts_with(prefix))
        .map(CompletionCandidate::new)
        .collect()
}

fn repository_and_manifest() -> Option<(PathBuf, PathBuf)> {
    let cwd = env::current_dir().ok()?;
    let repo = PathBuf::from(capture(&cwd, "git", ["rev-parse", "--show-toplevel"]).ok()?);
    let manifest = env::var_os("FORKCTL_MANIFEST")
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from("patches/fork.yaml"), PathBuf::from);
    let manifest = if manifest.is_absolute() { manifest } else { repo.join(manifest) };
    Some((repo, manifest))
}

fn git_private(repo: &Path, relative: &str) -> Option<PathBuf> {
    let output = command(repo, "git")
        .args(["rev-parse", "--git-path", relative])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(value.trim());
    Some(if path.is_absolute() { path } else { repo.join(path) })
}
