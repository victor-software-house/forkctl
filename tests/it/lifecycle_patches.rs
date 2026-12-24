//! Patch stack lifecycle: bootstrap, capture, contracts, reordering, and
//! codecs.

use std::fs;

use crate::common::lifecycle::{
    add_manifest_comment, assert_manifest_comment, commit_stale_export, create_source_patch,
};
use crate::common::{
    Fixture, git_capture, git_capture_dynamic, git_ok, git_ok_dynamic, isolated_command,
    json_output, read_manifest_json, stg_capture,
};

#[test]
fn bootstrap_and_fresh_clone_hydration_are_idempotent() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&["check"]);
    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]),
        "fork-tooling"
    );
    fixture.forkctl_ok(&["init"]);
    let manifest = read_manifest_json(&fixture.repo.join("patches/fork.yaml"));
    assert_eq!(
        manifest["contracts"]["required_text"][0]["path"],
        "base.txt"
    );
    assert_eq!(
        manifest["contracts"]["required_text"][0]["contains"],
        "base"
    );
}

#[test]
fn explicit_patch_workflow_captures_staged_and_generates_evidence() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "source-change",
        "-l",
        "source",
        "-p",
        "Change downstream source.",
        "-u",
        "not-submitted",
        "-d",
        "Upstream provides equivalent behavior.",
        "-s",
        "source.txt",
    ]);
    fixture.write_file("source.txt", "downstream\n");
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["check", "-s"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
    assert!(
        fixture
            .repo
            .join("patches/downstream/0001-source-change.patch")
            .is_file()
    );
    let series = stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]);
    assert_eq!(
        series.lines().collect::<Vec<_>>(),
        ["source-change", "fork-tooling"]
    );
}

#[test]
fn discover_restores_missing_mise_toml_from_workspace_snapshot() {
    let fixture = Fixture::new();
    fixture.write_git_private(
        "forkctl/workspace/mise.toml",
        "min_version = \"2026.7.7\"\n",
    );
    assert!(!fixture.repo.join("mise.toml").exists());
    fixture.forkctl_ok(&["status"]);
    assert_eq!(
        fs::read_to_string(fixture.repo.join("mise.toml")).unwrap(),
        "min_version = \"2026.7.7\"\n"
    );
}

#[test]
fn refresh_below_the_top_is_refused_without_rewrite_below() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "other.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", "lower"]);
    fixture.write_file("shared.txt", "lower updated\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);

    let refresh = fixture.forkctl(&["--format", "json", "patch", "refresh"]);
    assert!(!refresh.status.success());
    let refresh: serde_json::Value = serde_json::from_slice(&refresh.stdout).unwrap();
    assert_eq!(refresh["error"]["code"], "operation_conflict");
    assert!(
        refresh["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--rewrite-below")
    );
    assert_eq!(
        refresh["error"]["suggested_command"],
        "mise run fork patch create NAME"
    );
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
}

#[test]
fn patch_exports_do_not_depend_on_clone_configuration() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let export = fs::read_to_string(
        fixture
            .repo
            .join("patches/downstream/0001-source-change.patch"),
    )
    .unwrap();
    let index = export
        .lines()
        .find_map(|line| line.strip_prefix("index "))
        .unwrap();
    let (old, new) = index.split_once("..").unwrap();
    let new = new.split_once(' ').map_or(new, |(id, _mode)| id);
    assert_eq!((old.len(), new.len()), (40, 40), "{index}");

    git_ok(&fixture.repo, ["config", "core.abbrev", "12"]);
    git_ok(&fixture.repo, ["config", "stgit.diff-opts", "--no-prefix"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn complete_check_rejects_unexpected_tracked_patch_export() {
    let fixture = Fixture::new();
    commit_stale_export(&fixture);

    let check = fixture.forkctl(&["check"]);
    assert!(!check.status.success());
    assert!(
        String::from_utf8_lossy(&check.stderr)
            .contains("unexpected generated patch exports: patches/downstream/9999-stale.patch")
    );
}

#[test]
fn unstaged_deletion_is_reported_under_its_full_path() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.repo.join("PATCHES.md")).unwrap();

    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "dirty_worktree", "{check}");
    assert_eq!(
        check["error"]["details"]["paths"],
        serde_json::json!(["PATCHES.md"])
    );
}

#[test]
fn complete_check_reports_a_missing_ledger_as_check_failed() {
    let fixture = Fixture::new();
    git_ok(&fixture.repo, ["rm", "--quiet", "PATCHES.md"]);
    let refresh = isolated_command(&fixture.repo, "stg")
        .args(["refresh", "--patch", "fork-tooling", "--index"])
        .output()
        .unwrap();
    assert!(
        refresh.status.success(),
        "{}",
        String::from_utf8_lossy(&refresh.stderr)
    );

    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "check_failed", "{check}");
}

#[test]
fn yaml_manifest_preserves_disable_enable_and_remove_history() {
    let fixture = Fixture::new();
    add_manifest_comment(&fixture);
    create_source_patch(&fixture, "optional-feature", "optional.txt", "enabled\n");
    create_source_patch(&fixture, "later-feature", "later.txt", "later\n");

    let dry_run = fixture.forkctl_ok(&[
        "--format",
        "json",
        "patch",
        "disable",
        "optional-feature",
        "--reason",
        "Not needed in this host",
        "--dry-run",
    ]);
    assert!(dry_run.contains("patch.disable"));
    assert!(fixture.repo.join("optional.txt").is_file());

    fixture.forkctl_ok(&[
        "patch",
        "disable",
        "optional-feature",
        "--reason",
        "Not needed in this host",
    ]);
    assert!(!fixture.repo.join("optional.txt").exists());
    assert!(fixture.repo.join("later.txt").is_file());
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(
        status["result"]["patches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|patch| patch["name"] == "optional-feature" && patch["state"] == "disabled")
    );
    let manifest = read_manifest_json(&fixture.repo.join("patches/fork.yaml"));
    assert_eq!(
        manifest["disabled_patches"][0]["patch"]["name"],
        "optional-feature"
    );
    assert_manifest_comment(&fixture);
    fixture.forkctl_ok(&["publish"]);

    fixture.forkctl_ok(&["patch", "enable", "optional-feature"]);
    assert_manifest_comment(&fixture);
    assert_eq!(
        fs::read_to_string(fixture.repo.join("optional.txt")).unwrap(),
        "enabled\n"
    );
    assert!(fixture.repo.join("later.txt").is_file());
    fixture.forkctl_ok(&["publish"]);
    fixture.forkctl_ok(&["check"]);

    fixture.forkctl_ok(&[
        "patch",
        "remove",
        "optional-feature",
        "--reason",
        "Feature retired",
    ]);
    assert!(!fixture.repo.join("optional.txt").exists());
    assert!(fixture.repo.join("later.txt").is_file());
    fixture.forkctl_ok(&["publish"]);
    fixture.forkctl_ok(&["check"]);
    let manifest = read_manifest_json(&fixture.repo.join("patches/fork.yaml"));
    assert_eq!(
        manifest["disabled_patches"].as_array().unwrap().as_slice(),
        <&[serde_json::Value]>::default()
    );
    assert!(
        manifest["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"] == "patch_enabled")
    );
    assert!(
        !manifest["patches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|patch| patch["name"] == "optional-feature")
    );
    assert!(
        manifest["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"] == "patch_removed")
    );
    assert_manifest_comment(&fixture);
}

#[test]
fn staged_check_rejects_out_of_scope_paths() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "source-change",
        "-l",
        "source",
        "-p",
        "Change source.",
        "-u",
        "not-submitted",
        "-d",
        "Upstream changes.",
        "-s",
        "source.txt",
    ]);
    fixture.write_file("README.md", "outside\n");
    git_ok(&fixture.repo, ["add", "README.md"]);
    let output = fixture.forkctl(&["check", "-s"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("outside patch"));
}

#[test]
fn contract_edit_preflights_and_refreshes_bookkeeping() {
    let fixture = Fixture::new();
    let manifest_path = fixture.repo.join("patches/fork.yaml");
    let before = fs::read(&manifest_path).unwrap();

    fixture.forkctl_ok(&[
        "contract",
        "edit",
        "--clear",
        "--allow-base",
        "vendor/**",
        "--required-text",
        "base.txt=base",
        "--dry-run",
    ]);
    assert_eq!(fs::read(&manifest_path).unwrap(), before);

    fixture.forkctl_ok(&[
        "contract",
        "edit",
        "--clear",
        "--allow-base",
        "vendor/**",
        "--required-text",
        "base.txt=base",
    ]);
    fixture.forkctl_ok(&["check"]);
    let manifest = read_manifest_json(&manifest_path);
    assert_eq!(manifest["contracts"]["allow_base"][0], "vendor/**");

    let valid = fs::read(&manifest_path).unwrap();
    let rejected = fixture.forkctl(&[
        "--format",
        "json",
        "contract",
        "edit",
        "--required-text",
        "missing.txt=required",
    ]);
    assert!(!rejected.status.success());
    assert_eq!(fs::read(&manifest_path).unwrap(), valid);
}

#[test]
fn patch_layer_change_reorders_series_and_exports() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "first-source", "first.txt", "first\n");
    create_source_patch(&fixture, "second-source", "second.txt", "second\n");

    fixture.forkctl_ok(&["patch", "edit", "first-source", "--layer", "tooling"]);
    fixture.forkctl_ok(&["check"]);

    let series = stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]);
    assert_eq!(
        series.lines().collect::<Vec<_>>(),
        ["second-source", "first-source", "fork-tooling"]
    );
    assert!(
        fixture
            .repo
            .join("patches/downstream/0001-second-source.patch")
            .is_file()
    );
    assert!(
        !fixture
            .repo
            .join("patches/downstream/0001-first-source.patch")
            .exists()
    );
    assert!(
        !fixture
            .repo
            .join("patches/downstream/0002-second-source.patch")
            .exists()
    );
    assert!(!fixture.git_private_path("forkctl/operation.json").exists());
}

#[test]
fn bookkeeping_patch_edit_remains_final_after_source_patches() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "source\n");
    fixture.forkctl_ok(&["patch", "select", "fork-tooling"]);

    fixture.forkctl_ok(&[
        "patch",
        "edit",
        "fork-tooling",
        "--add-scope",
        ".github/workflows/release.yml",
    ]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);

    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"])
            .lines()
            .collect::<Vec<_>>(),
        ["source-change", "fork-tooling"]
    );
    let manifest = read_manifest_json(&fixture.repo.join("patches/fork.yaml"));
    assert!(
        manifest["patches"][1]["scope"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == ".github/workflows/release.yml")
    );
}

#[test]
fn patch_edit_keeps_the_scope_over_changed_paths() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let head = git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD"]);

    let output = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "edit",
        "source-change",
        "--remove-scope",
        "source.txt",
        "--add-scope",
        "other.txt",
    ]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "invalid_request");
    let message = output["error"]["message"].as_str().unwrap();
    assert!(message.contains("uncovered: source.txt"), "{message}");
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD"]),
        head
    );
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn contract_edit_regenerates_every_export() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    commit_stale_export(&fixture);

    fixture.forkctl_ok(&["contract", "edit", "--required-text", "base.txt=base"]);
    assert!(
        !fixture
            .repo
            .join("patches/downstream/9999-stale.patch")
            .exists()
    );
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn no_op_refresh_does_not_create_an_operation() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    let output = fixture.forkctl(&["--format", "json", "patch", "refresh", "--rewrite-below"]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "capture_conflict");
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
}

#[test]
fn refresh_dry_run_is_non_mutating() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "source-change",
        "-l",
        "source",
        "-p",
        "Change source.",
        "-u",
        "not-submitted",
        "-d",
        "Upstream changes.",
        "-s",
        "source.txt",
    ]);
    fixture.write_file("source.txt", "downstream\n");
    git_ok(&fixture.repo, ["add", "source.txt"]);
    let head = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    fixture.forkctl_ok(&["patch", "refresh", "--dry-run"]);
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), head);
    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]),
        "fork-tooling"
    );
}

#[test]
fn json_status_is_one_clean_envelope() {
    let fixture = Fixture::new();
    let output = fixture.api_call(
        "execute",
        &serde_json::json!({"command":"status","arguments":{}}),
    );
    assert!(output.status.success());
    assert_eq!(output.stderr, b"");
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["status"], "success");
    assert_eq!(response["command"], "status");
}

#[test]
fn json_manifest_is_a_first_class_lifecycle_codec() {
    let fixture = Fixture::new_with_manifest("patches/fork.json");
    let path = fixture.repo.join("patches/fork.json");
    let initial: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(initial["schema"], 2);

    fixture.forkctl_ok(&["contract", "edit", "--allow-base", "vendor/**"]);
    let rewritten = fs::read(&path).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&rewritten).unwrap();
    assert_eq!(value["contracts"]["allow_base"][0], "vendor/**");
    assert!(
        rewritten.starts_with(b"{"),
        "JSON manifest was not preserved"
    );

    let api = fixture.api_call(
        "execute",
        &serde_json::json!({"command":"status","arguments":{}}),
    );
    assert!(api.status.success());
    assert_eq!(api.stderr, b"");
    let response: serde_json::Value = serde_json::from_slice(&api.stdout).unwrap();
    assert_eq!(response["status"], "success");
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn a_branch_without_upstream_names_the_fix() {
    let fixture = Fixture::new();
    git_ok_dynamic(&fixture.repo, &["branch", "--unset-upstream"]);

    let output = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "invalid_request", "{output}");
    assert_eq!(
        output["error"]["message"],
        "branch main tracks no upstream, expected origin/main"
    );
    assert_eq!(
        output["error"]["suggested_command"],
        "git branch --set-upstream-to=origin/main main"
    );
}
