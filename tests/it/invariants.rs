//! Product invariants that hold across commands.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use indoc::{formatdoc, indoc};
use serde_json::Value;

use crate::common::{Fixture, assert_success, bare_forkctl, isolated_command};

#[derive(Debug, Eq, PartialEq)]
struct RepoSnapshot {
    head: Vec<u8>,
    index_tree: Vec<u8>,
    refs: Vec<u8>,
    stg_series: Vec<u8>,
    worktree: Vec<(String, Vec<u8>)>,
    git_metadata: Vec<(String, Vec<u8>)>,
}

struct FailureCase {
    command: &'static str,
    arguments: Value,
    expected_code: &'static str,
    prepare: fn(&Fixture),
}

#[test]
fn every_mutation_has_a_typed_non_mutating_failure_case() {
    let cases = failure_cases();
    let represented = cases
        .iter()
        .map(|case| case.command.to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(represented.len(), cases.len(), "duplicate mutation case");

    let schema_commands = schema_commands();
    let read_only = BTreeSet::from([
        "check".to_owned(),
        "operation.status".to_owned(),
        "patch.list".to_owned(),
        "patch.show".to_owned(),
        "status".to_owned(),
    ]);
    let expected_mutations = schema_commands
        .difference(&read_only)
        .cloned()
        .collect::<BTreeSet<_>>();
    assert_eq!(
        represented, expected_mutations,
        "every protocol mutation needs an expected-failure invariant"
    );

    for case in cases {
        let fixture = Fixture::new();
        (case.prepare)(&fixture);
        let before = snapshot(&fixture.repo);
        let output = fixture.api_call(
            "execute",
            &serde_json::json!({
                "command": case.command,
                "arguments": case.arguments,
            }),
        );
        if output.status.success() {
            let message = formatdoc! {
                "
                {command} unexpectedly succeeded:
                {stdout}
                ",
                command = case.command,
                stdout = String::from_utf8_lossy(&output.stdout),
            };
            panic!("{message}");
        }
        assert!(output.stderr.is_empty(), "{} wrote stderr", case.command);
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            response["error"]["code"], case.expected_code,
            "{} returned the wrong client error: {response}",
            case.command
        );
        assert_ne!(response["error"]["code"], "internal_error");
        assert_eq!(
            before,
            snapshot(&fixture.repo),
            "{} mutated repository state on failure",
            case.command
        );
    }
}

fn failure_cases() -> Vec<FailureCase> {
    vec![
        case(
            "init",
            serde_json::json!({"upstream_remote":"unexpected"}),
            "invalid_request",
        ),
        case(
            "patch.create",
            serde_json::json!({
                "name":"fork-tooling",
                "layer":"tooling",
                "purpose":"duplicate",
                "upstream_status":"not-submitted",
                "drop_when":"never",
                "scope":["FORK.md"]
            }),
            "invalid_request",
        ),
        case(
            "patch.select",
            serde_json::json!({"patch":"missing"}),
            "patch_not_found",
        ),
        case(
            "patch.edit",
            serde_json::json!({"patch":"missing","purpose":"changed"}),
            "patch_not_found",
        ),
        case(
            "patch.refresh",
            serde_json::json!({"capture":{"source":"staged"}}),
            "active_patch_required",
        ),
        case(
            "patch.finish",
            serde_json::json!({}),
            "active_patch_required",
        ),
        case(
            "patch.remove",
            serde_json::json!({"patch":"missing","reason":"not present"}),
            "patch_not_found",
        ),
        case(
            "patch.disable",
            serde_json::json!({"patch":"missing","reason":"not present"}),
            "patch_not_found",
        ),
        case(
            "patch.enable",
            serde_json::json!({"patch":"missing"}),
            "invalid_request",
        ),
        case(
            "contract.edit",
            serde_json::json!({"clear":false,"allow_base":[],"required_text":[]}),
            "invalid_request",
        ),
        FailureCase {
            command: "upgrade",
            arguments: serde_json::json!({}),
            expected_code: "manifest_invalid",
            prepare: declare_unknown_schema,
        },
        case("rebase", serde_json::json!({"onto":""}), "invalid_request"),
        FailureCase {
            command: "publish",
            arguments: serde_json::json!({}),
            expected_code: "active_patch_exists",
            prepare: create_active_patch,
        },
        case(
            "operation.continue",
            serde_json::json!({}),
            "invalid_request",
        ),
        case(
            "operation.abort",
            serde_json::json!({"confirmed":true}),
            "invalid_request",
        ),
    ]
}

fn case(command: &'static str, arguments: Value, expected_code: &'static str) -> FailureCase {
    FailureCase {
        command,
        arguments,
        expected_code,
        prepare: |_| {},
    }
}

/// A manifest at a schema neither this forkctl nor its upgrade reads.
fn declare_unknown_schema(fixture: &Fixture) {
    let path = fixture.repo.join("patches/fork.yaml");
    let manifest = fs::read_to_string(&path).unwrap();
    let inline = indoc! {"

        schema: 2
    "};
    assert!(
        manifest.starts_with("schema: 2\n") || manifest.contains(inline),
        "{manifest}"
    );
    fixture.write_file(
        "patches/fork.yaml",
        &manifest.replacen("schema: 2\n", "schema: 3\n", 1),
    );
}

fn create_active_patch(fixture: &Fixture) {
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "draft",
        "--layer",
        "source",
        "--purpose",
        "unpublished draft",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "never",
        "--scope",
        "base.txt",
    ]);
}

fn schema_commands() -> BTreeSet<String> {
    let output = bare_forkctl()
        .args(["api", "schema", "--document", "invocation"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let schema: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut commands = BTreeSet::new();
    collect_commands(&schema, &mut commands);
    commands
}

fn snapshot(repo: &Path) -> RepoSnapshot {
    let git_dir = PathBuf::from(capture_ok(repo, "git", &["rev-parse", "--git-dir"]));
    let git_dir = if git_dir.is_absolute() { git_dir } else { repo.join(git_dir) };
    let mut worktree = Vec::new();
    snapshot_files(repo, repo, Some(".git"), &mut worktree);
    let mut git_metadata = Vec::new();
    snapshot_files(&git_dir, &git_dir, Some("objects"), &mut git_metadata);
    // git status may rewrite the index to refresh stat data; index_tree covers
    // its content.
    git_metadata.retain(|(path, _)| path != "index");
    RepoSnapshot {
        head: capture_ok_bytes(repo, "git", &["rev-parse", "HEAD"]),
        index_tree: capture_ok_bytes(repo, "git", &["write-tree"]),
        refs: capture_ok_bytes(repo, "git", &["show-ref", "--head", "--dereference"]),
        stg_series: capture_ok_bytes(repo, "stg", &["series", "--all", "--no-prefix"]),
        worktree,
        git_metadata,
    }
}

fn capture_ok(dir: &Path, program: &str, args: &[&str]) -> String {
    String::from_utf8(capture_ok_bytes(dir, program, args))
        .unwrap()
        .trim()
        .to_owned()
}

fn capture_ok_bytes(dir: &Path, program: &str, args: &[&str]) -> Vec<u8> {
    let output = isolated_command(dir, program).args(args).output().unwrap();
    assert_success(&format!("{program} {args:?}"), &output);
    output.stdout
}

fn snapshot_files(
    root: &Path,
    directory: &Path,
    excluded_entry: Option<&str>,
    files: &mut Vec<(String, Vec<u8>)>,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut paths = entries
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        if path.file_name().and_then(OsStr::to_str) == excluded_entry {
            continue;
        }
        if path.is_dir() {
            snapshot_files(root, &path, excluded_entry, files);
        } else {
            files.push((
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                fs::read(path).unwrap(),
            ));
        }
    }
}

fn collect_commands(value: &Value, commands: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            if let Some(command) = object
                .get("properties")
                .and_then(|properties| properties.get("command"))
                .and_then(|command| command.get("const"))
                .and_then(Value::as_str)
            {
                commands.insert(command.to_owned());
            }
            for value in object.values() {
                collect_commands(value, commands);
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_commands(value, commands);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}
