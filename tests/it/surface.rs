//! Full CLI surface snapshot suite (`--help`, `skill`, and `describe`) for
//! `forkctl`.

use std::collections::BTreeSet;
use std::path::Path;

use ctl_core::catalog::SurfaceCase;
use ctl_core::fixture::{SurfaceRunner, assert_surface_snapshots};
use serde_json::Value;

use crate::common::empty_dir;

fn forkctl_runner(dir: &Path) -> SurfaceRunner {
    SurfaceRunner::builder()
        .binary(env!("CARGO_BIN_EXE_forkctl"))
        .cwd(dir)
        .redact_version(env!("CARGO_PKG_VERSION"))
        .build()
}

fn sanitize_segment(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn topic_slugs(runner: &SurfaceRunner) -> Vec<String> {
    runner
        .run(["skill", "--topics"])
        .lines()
        .filter_map(|line| {
            let (slug, _) = line.trim().strip_prefix("| `")?.split_once('`')?;
            Some(slug.to_owned())
        })
        .collect()
}

fn command_prefixes(entry: &Value) -> impl Iterator<Item = Vec<String>> {
    let exposed = entry["expose"]["cli"].as_bool().unwrap_or(true);
    let segments: Vec<String> = exposed
        .then(|| entry["path"].as_array())
        .flatten()
        .into_iter()
        .flatten()
        .filter_map(|part| part.as_str().map(str::to_owned))
        .collect();
    (1..=segments.len()).map(move |depth| segments[..depth].to_vec())
}

fn visible_command_paths(runner: &SurfaceRunner) -> Vec<Vec<String>> {
    let raw = runner.run(["describe", "--format", "json"]);
    let doc: Value = serde_json::from_str(&raw).expect("describe --format json must parse");
    let seen: BTreeSet<Vec<String>> = doc["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(command_prefixes)
        .collect();
    seen.into_iter().collect()
}

#[test]
fn surface_skill_snapshots() {
    let dir = empty_dir();
    let runner = forkctl_runner(dir.path());
    let mut cases = vec![
        SurfaceCase::new("skill_stub", ["skill", "--stub"]),
        SurfaceCase::new("skill_guide", ["skill"]),
        SurfaceCase::new("skill_frontmatter", ["skill", "--frontmatter"]),
        SurfaceCase::new("skill_full", ["skill", "--full"]),
        SurfaceCase::new("skill_topics", ["skill", "--topics"]),
    ];
    cases.extend(topic_slugs(&runner).into_iter().map(|slug| {
        let name = format!("skill_topic_{}", sanitize_segment(&slug));
        SurfaceCase::new(name, ["skill".to_owned(), slug])
    }));
    assert_surface_snapshots! {
        runner: runner,
        cases: cases,
    };
}

#[test]
fn surface_help_snapshots() {
    let dir = empty_dir();
    let runner = forkctl_runner(dir.path());
    let mut cases = vec![
        SurfaceCase::new("help_root_short", ["-h"]),
        SurfaceCase::new("help_root_long", ["--help"]),
    ];
    cases.extend(visible_command_paths(&runner).into_iter().map(|mut path| {
        let slug = path
            .iter()
            .map(|seg| sanitize_segment(seg))
            .collect::<Vec<_>>()
            .join("__");
        path.push("--help".to_owned());
        SurfaceCase::new(format!("help_{slug}_long"), path)
    }));
    assert_surface_snapshots! {
        runner: runner,
        cases: cases,
    };
}

#[test]
fn surface_describe_snapshots() {
    let dir = empty_dir();
    let runner = forkctl_runner(dir.path());
    let cases = vec![SurfaceCase::new(
        "describe_root",
        ["describe", "--format", "json"],
    )];
    assert_surface_snapshots! {
        runner: runner,
        cases: cases,
    };
}
