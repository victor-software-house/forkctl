//! Pre-commit hooks, lockfile rewrites, dirty-hook recovery, and nested Git
//! env.

use std::fs;

use indoc::{formatdoc, indoc};
use insta::assert_snapshot;

use crate::common::{
    Fixture, assert_success, forkctl_command, git_capture, git_capture_dynamic, git_ok,
    lifecycle::{
        commit_stale_export, create_source_patch, install_lockfile_hook,
        stage_tracked_lockfile_patch,
    },
    read_manifest_json, snapshot_settings, stg_capture,
};

#[test]
fn refresh_consumes_pre_commit_hook_modified_index() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "hook-format",
        "--layer",
        "source",
        "--purpose",
        "format through the existing hook",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "upstream adopts formatting",
        "--scope",
        "hook.txt",
    ]);
    fixture.install_hook(
        "pre-commit",
        indoc! {r"
            #!/bin/sh
            printf 'formatted\n' > hook.txt
            git add hook.txt
        "},
    );
    fixture.write_file("hook.txt", "raw\n");
    git_ok(&fixture.repo, ["add", "hook.txt"]);

    fixture.forkctl_ok(&["patch", "refresh"]);
    assert_eq!(
        fs::read_to_string(fixture.repo.join("hook.txt")).unwrap(),
        "formatted\n"
    );
    let commit = stg_capture(&fixture.repo, ["id", "hook-format", "--"]);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["show", &format!("{commit}:hook.txt")]),
        "formatted"
    );
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn refresh_left_dirty_by_a_hook_names_its_recovery() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "hook-lock",
        "--layer",
        "source",
        "--purpose",
        "change source while a hook regenerates a lockfile",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "upstream provides equivalent behavior",
        "--scope",
        "hook-lock.txt",
    ]);
    install_lockfile_hook(&fixture);
    fixture.write_file("hook-lock.txt", "downstream\n");
    git_ok(&fixture.repo, ["add", "hook-lock.txt"]);

    let output = fixture.forkctl(&["--format", "json", "patch", "refresh"]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "dirty_worktree");
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    let operation = &status["result"]["operation"];
    assert_eq!(operation["phase"], "checking");
    assert_eq!(
        operation["next_actions"],
        serde_json::json!([
            "fix what the check reported: stage paths a hook rewrote that the patch owns, and restore the others",
            "mise run fork operation continue",
            "or discard the operation: mise run fork operation abort --yes",
        ])
    );

    let output = fixture.forkctl(&["--format", "json", "patch", "finish"]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "operation_in_progress");

    fs::remove_file(fixture.repo.join("tool.lock")).unwrap();
    fixture.forkctl_ok(&["operation", "continue"]);
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["active_patch"]["patch"], "hook-lock");
    assert!(status["result"]["operation"].is_null());
    fixture.forkctl_ok(&["patch", "finish"]);
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["active_patch"].is_null());
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn refresh_with_a_hook_rewriting_an_owned_file_continues_once_staged() {
    let fixture = Fixture::new();
    stage_tracked_lockfile_patch(&fixture);

    let refresh = fixture.forkctl(&["--format", "json", "patch", "refresh"]);
    assert!(!refresh.status.success());
    let refresh: serde_json::Value = serde_json::from_slice(&refresh.stdout).unwrap();
    assert_eq!(refresh["error"]["code"], "dirty_worktree");

    git_ok(&fixture.repo, ["add", "tool.lock"]);
    fixture.forkctl_ok(&["operation", "continue"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["show", "HEAD~1:tool.lock"]),
        "locked"
    );
}

#[test]
fn edit_with_a_hook_rewriting_an_owned_file_continues_once_staged() {
    let fixture = Fixture::new();
    stage_tracked_lockfile_patch(&fixture);
    fs::remove_file(fixture.repo.join(".git/hooks/pre-commit")).unwrap();
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    install_lockfile_hook(&fixture);

    let edit = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "edit",
        "locked-source",
        "--purpose",
        "Changed purpose.",
    ]);
    assert!(!edit.status.success());
    let edit: serde_json::Value = serde_json::from_slice(&edit.stdout).unwrap();
    assert_eq!(edit["error"]["code"], "dirty_worktree");

    git_ok(&fixture.repo, ["add", "tool.lock"]);
    fixture.forkctl_ok(&["operation", "continue"]);
    fixture.forkctl_ok(&["check"]);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["show", "HEAD~1:tool.lock"]),
        "locked"
    );
}

#[test]
fn abort_discards_a_tracked_file_a_hook_rewrote() {
    let fixture = Fixture::new();
    let head = git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD"]);
    stage_tracked_lockfile_patch(&fixture);
    let refresh = fixture.forkctl(&["patch", "refresh"]);
    assert!(!refresh.status.success());
    fs::remove_file(fixture.repo.join(".git/hooks/pre-commit")).unwrap();

    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD"]),
        head
    );
}

#[test]
fn patch_edit_left_dirty_by_a_hook_names_its_recovery() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    install_lockfile_hook(&fixture);

    let output = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "edit",
        "source-change",
        "--purpose",
        "Changed purpose.",
    ]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "dirty_worktree");
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    let operation = &status["result"]["operation"];
    assert_eq!(operation["phase"], "checking");
    assert_eq!(
        operation["next_actions"],
        serde_json::json!([
            "fix what the check reported: stage paths a hook rewrote that the patch owns, and restore the others",
            "mise run fork operation continue",
            "or discard the operation: mise run fork operation abort --yes",
        ])
    );

    fs::remove_file(fixture.repo.join("tool.lock")).unwrap();
    fixture.forkctl_ok(&["operation", "continue"]);
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    let manifest = read_manifest_json(&fixture.repo.join("patches/fork.yaml"));
    let purpose = manifest["patches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|patch| patch["name"] == "source-change")
        .unwrap()["purpose"]
        .clone();
    assert_eq!(purpose, "Changed purpose.");
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn patch_remove_left_dirty_by_a_hook_names_its_recovery() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    install_lockfile_hook(&fixture);

    let output = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "remove",
        "source-change",
        "--reason",
        "obsolete",
    ]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "dirty_worktree");
    let pretty_status = fixture.forkctl_ok(&["operation", "status"]);
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    let operation = &status["result"]["operation"];
    let operation_id = operation["id"].as_str().unwrap();
    snapshot_settings([(operation_id, "<operation-id>")]).bind(|| {
        assert_snapshot!("active_operation_status_pretty", pretty_status);
    });
    assert_eq!(operation["phase"], "ready_to_publish");
    assert_eq!(
        operation["next_actions"],
        serde_json::json!([
            "fix what the check reported: restore or remove paths a hook left dirty; the commits are already written",
            "mise run fork publish, which checks again",
            "or discard the operation: mise run fork operation abort --yes",
        ])
    );

    fs::remove_file(fixture.repo.join(".git/hooks/pre-commit")).unwrap();
    fs::remove_file(fixture.repo.join("tool.lock")).unwrap();
    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn abort_ends_the_operation_when_the_restored_stack_fails_check() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    commit_stale_export(&fixture);
    let head = git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD"]);
    install_lockfile_hook(&fixture);
    let edit = fixture.forkctl(&[
        "patch",
        "edit",
        "source-change",
        "--purpose",
        "Changed purpose.",
    ]);
    assert!(!edit.status.success());
    fs::remove_file(fixture.repo.join(".git/hooks/pre-commit")).unwrap();
    fs::remove_file(fixture.repo.join("tool.lock")).unwrap();

    let abort = fixture.forkctl(&["--format", "json", "operation", "abort", "--yes"]);
    assert!(!abort.status.success());
    let abort: serde_json::Value = serde_json::from_slice(&abort.stdout).unwrap();
    assert_eq!(abort["error"]["code"], "check_failed");
    let message = abort["error"].to_string();
    assert!(message.contains("was aborted"), "{message}");
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD"]),
        head
    );

    fixture.forkctl_ok(&[
        "patch",
        "edit",
        "source-change",
        "--purpose",
        "Changed purpose.",
    ]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn documented_staged_check_hook_accepts_source_and_bookkeeping_refreshes() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "hook-check",
        "--layer",
        "source",
        "--purpose",
        "validate source and generated bookkeeping scopes",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "upstream provides equivalent behavior",
        "--scope",
        "hook-check.txt",
    ]);
    fixture.install_hook(
        "pre-commit",
        &formatdoc! {
            "
            #!/bin/sh
            exec '{bin}' --manifest patches/fork.yaml check -s >/dev/null
            ",
            bin = env!("CARGO_BIN_EXE_forkctl"),
        },
    );
    fixture.write_file("hook-check.txt", "downstream\n");
    git_ok(&fixture.repo, ["add", "hook-check.txt"]);

    fixture.forkctl_ok(&["patch", "refresh"]);
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["active_patch"]["patch"], "hook-check");
    assert!(status["result"]["operation"].is_null());
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn hook_exported_git_environment_does_not_contaminate_nested_clone() {
    let fixture = Fixture::new();
    let git_dir = git_capture(&fixture.repo, ["rev-parse", "--git-dir"]);
    let output = forkctl_command(&fixture.repo)
        .args(["--manifest", "patches/fork.yaml", "check"])
        .env("GIT_DIR", fixture.repo.join(git_dir))
        .env("GIT_WORK_TREE", &fixture.repo)
        .output()
        .unwrap();
    assert_success("nested check", &output);
}
