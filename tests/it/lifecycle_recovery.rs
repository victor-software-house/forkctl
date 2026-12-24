//! Schema upgrades, conflict journals, operation abort, recovery tags, and
//! input limits.

use std::fs;

use indoc::indoc;

use crate::common::lifecycle::{
    add_manifest_comment, advance_upstream, assert_manifest_comment, create_source_patch,
    write_schema_1_bookkeeping,
};
use crate::common::{
    Fixture, git_capture, git_capture_dynamic, git_ok, git_ok_dynamic, isolated_command,
    stg_capture, stg_ok_dynamic,
};

#[test]
fn upgrade_rewrites_a_schema_1_manifest_in_place() {
    let fixture = Fixture::new();
    add_manifest_comment(&fixture);
    create_source_patch(&fixture, "kept-feature", "kept.txt", "kept\n");
    create_source_patch(&fixture, "retired-feature", "retired.txt", "retired\n");
    fixture.forkctl_ok(&[
        "patch",
        "remove",
        "retired-feature",
        "--reason",
        "Feature retired",
    ]);
    // `patch remove` leaves its operation ready to publish, and `status`
    // reads an operation's manifest snapshot, not the tracked file.
    fixture.forkctl_ok(&["publish"]);
    let manifest_path = fixture.repo.join("patches/fork.yaml");
    let ledger_path = fixture.repo.join("PATCHES.md");
    let (current, ledger, earlier) = write_schema_1_bookkeeping(&fixture);

    let status = fixture.forkctl(&["--format", "json", "status"]);
    assert!(!status.status.success());
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["error"]["code"], "manifest_invalid", "{status}");
    let message = status["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("no error message: {status}"));
    assert!(message.contains("mise run fork upgrade"), "{status}");

    let operation = fixture.write_git_private("forkctl/operation.json", "{}\n");
    let refused = fixture.forkctl(&["--format", "json", "upgrade"]);
    assert!(!refused.status.success());
    let refused: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(refused["error"]["code"], "operation_conflict", "{refused}");
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), earlier);
    fs::remove_file(&operation).unwrap();

    fixture.forkctl_ok(&["upgrade", "-n"]);
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), earlier);

    let upgraded = fixture.forkctl_ok(&["--format", "json", "upgrade"]);
    let upgraded: serde_json::Value = serde_json::from_str(&upgraded).unwrap();
    assert_eq!(upgraded["result"]["from_schema"], 1, "{upgraded}");
    assert_eq!(upgraded["result"]["to_schema"], 2, "{upgraded}");
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), current);
    assert_eq!(fs::read_to_string(&ledger_path).unwrap(), ledger);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["status", "--porcelain"]),
        ""
    );
    fixture.forkctl_ok(&["check"]);

    let again = fixture.forkctl_ok(&["--format", "json", "upgrade"]);
    let again: serde_json::Value = serde_json::from_str(&again).unwrap();
    assert_eq!(again["result"]["from_schema"], 2, "{again}");
    assert!(again["result"]["check"].is_null(), "{again}");
}

#[test]
fn upgrade_after_a_failed_refresh_refuses_the_uncommitted_rewrite() {
    let fixture = Fixture::new();
    let manifest_path = fixture.repo.join("patches/fork.yaml");
    let (current, _ledger, _earlier) = write_schema_1_bookkeeping(&fixture);

    // The hook fails the bookkeeping refresh after the rewrite is on disk.
    let hook = fixture.install_hook(
        "pre-commit",
        indoc! {"
            #!/bin/sh
            exit 1
        "},
    );
    let failed = fixture.forkctl(&["--format", "json", "upgrade"]);
    assert!(!failed.status.success());
    let failed: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert!(
        failed["error"]
            .to_string()
            .contains("mise run fork patch refresh"),
        "{failed}"
    );
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), current);

    let again = fixture.forkctl(&["--format", "json", "upgrade"]);
    assert!(!again.status.success());
    let again: serde_json::Value = serde_json::from_slice(&again.stdout).unwrap();
    assert_eq!(again["error"]["code"], "dirty_worktree", "{again}");

    // The commands the first error names finish the commit.
    fs::remove_file(&hook).unwrap();
    fixture.forkctl_ok(&["patch", "select", "fork-tooling"]);
    git_ok(&fixture.repo, ["add", "patches/fork.yaml", "PATCHES.md"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["status", "--porcelain"]),
        ""
    );
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn upgrade_stopped_while_writing_names_the_undo() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "kept-feature", "kept.txt", "kept\n");
    let manifest_path = fixture.repo.join("patches/fork.yaml");
    let (current, _ledger, earlier) = write_schema_1_bookkeeping(&fixture);

    // A read-only exports directory stops write_generated after the
    // manifest is written. Git tracks no directory mode, so the worktree
    // stays clean.
    fixture.set_dir_readonly("patches/downstream");
    let failed = fixture.forkctl(&["--format", "json", "upgrade"]);
    fixture.set_dir_writable("patches/downstream");
    assert!(!failed.status.success());
    let failed: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    let undo = "git restore --source=HEAD --staged --worktree -- patches/fork.yaml PATCHES.md patches/downstream";
    assert!(failed["error"].to_string().contains(undo), "{failed}");
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), current);

    let again = fixture.forkctl(&["--format", "json", "upgrade"]);
    assert!(!again.status.success());
    let again: serde_json::Value = serde_json::from_slice(&again.stdout).unwrap();
    assert_eq!(again["error"]["code"], "dirty_worktree", "{again}");

    // The undo the error names puts back the schema 1 files, and the
    // upgrade then runs to the end.
    git_ok(
        &fixture.repo,
        [
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
            "patches/fork.yaml",
            "PATCHES.md",
            "patches/downstream",
        ],
    );
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), earlier);
    let upgraded = fixture.forkctl_ok(&["--format", "json", "upgrade"]);
    let upgraded: serde_json::Value = serde_json::from_str(&upgraded).unwrap();
    assert_eq!(upgraded["result"]["from_schema"], 1, "{upgraded}");
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), current);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["status", "--porcelain"]),
        ""
    );
}

#[test]
fn lower_patch_refresh_conflict_can_continue_from_typed_journal() {
    let fixture = Fixture::new();
    add_manifest_comment(&fixture);
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", "lower"]);
    fixture.write_file("shared.txt", "lower updated\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);

    let refresh = fixture.forkctl(&["--format", "json", "patch", "refresh", "--rewrite-below"]);
    assert!(!refresh.status.success());
    let refresh: serde_json::Value = serde_json::from_slice(&refresh.stdout).unwrap();
    assert_eq!(refresh["error"]["code"], "subprocess_failed");

    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["operation"]["command"], "patch_refresh");
    assert_eq!(status["result"]["operation"]["phase"], "conflict");

    fixture.write_file("shared.txt", "lower updated\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    let first_continue = fixture.forkctl(&["operation", "continue"]);
    assert!(!first_continue.status.success());
    fixture.write_file(
        "shared.txt",
        indoc! {"
            lower updated
            upper
        "},
    );
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    // The bookkeeping patch is popped, so continue edits the snapshotted
    // manifest text.
    assert!(!fixture.repo.join("patches/fork.yaml").exists());
    fixture.forkctl_ok(&["operation", "continue"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
    assert_manifest_comment(&fixture);
}

#[test]
fn continue_without_a_manifest_source_snapshot_names_its_recovery() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", "lower"]);
    fixture.write_file("shared.txt", "lower updated\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(
        !fixture
            .forkctl(&["patch", "refresh", "--rewrite-below"])
            .status
            .success()
    );
    // An operation that an earlier forkctl started has no manifest.source
    // snapshot.
    fs::remove_file(fixture.git_private_path("forkctl/manifest.source")).unwrap();

    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(!fixture.forkctl(&["operation", "continue"]).status.success());
    fixture.write_file(
        "shared.txt",
        indoc! {"
            lower updated
            upper
        "},
    );
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    let output = fixture.forkctl(&["--format", "json", "operation", "continue"]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "operation_conflict");
    assert!(
        output["error"]["message"]
            .as_str()
            .unwrap()
            .contains("operation abort --yes"),
        "{output}"
    );
    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
}

#[test]
fn patch_disable_and_enable_conflicts_continue_from_typed_journal() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");

    let disable = fixture.forkctl(&[
        "--format", "json", "patch", "disable", "lower", "--reason", "paused",
    ]);
    assert!(!disable.status.success());
    fixture.write_file("shared.txt", "upper\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    stg_ok_dynamic(&fixture.repo, &["refresh"]);
    fixture.forkctl_ok(&["operation", "continue"]);
    fixture.forkctl_ok(&["publish"]);

    let enable = fixture.forkctl(&["--format", "json", "patch", "enable", "lower"]);
    assert!(!enable.status.success());
    fixture.write_file("shared.txt", "upper\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    stg_ok_dynamic(&fixture.repo, &["refresh"]);
    fixture.forkctl_ok(&["operation", "continue"]);
    fixture.forkctl_ok(&["publish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn patch_layer_reorder_conflict_can_continue_from_typed_journal() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");

    let edit = fixture.forkctl(&[
        "--format", "json", "patch", "edit", "lower", "--layer", "tooling",
    ]);
    assert!(!edit.status.success());
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["operation"]["command"], "patch_edit");
    assert_eq!(status["result"]["operation"]["phase"], "conflict");

    fixture.write_file("shared.txt", "upper\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    let first_continue = fixture.forkctl(&["operation", "continue"]);
    assert!(!first_continue.status.success());
    fixture.write_file("shared.txt", "lower\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    fixture.forkctl_ok(&["operation", "continue"]);
    fixture.forkctl_ok(&["check"]);
    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"])
            .lines()
            .collect::<Vec<_>>(),
        ["upper", "lower", "fork-tooling"]
    );
}

#[test]
fn patch_refresh_abort_restores_stack_and_active_patch() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", "lower"]);
    let old_tip = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    let old_series = stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]);
    fixture.write_file("shared.txt", "lower updated\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(
        !fixture
            .forkctl(&["patch", "refresh", "--rewrite-below"])
            .status
            .success()
    );

    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), old_tip);
    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]),
        old_series
    );
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["active_patch"]["patch"], "lower");
    assert!(status["result"]["operation"].is_null());
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn abort_restores_patch_names_longer_than_stgit_namelength() {
    let fixture = Fixture::new();
    let lower = "resolve-deleted-and-answered-threads";
    assert!(lower.len() > 30);
    let namelength = isolated_command(&fixture.repo, "git")
        .args(["config", "--get", "stgit.namelength"])
        .current_dir(&fixture.repo)
        .output()
        .unwrap();
    assert!(
        !namelength.status.success(),
        "stgit.namelength must be unset"
    );
    create_source_patch(&fixture, lower, "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", lower]);
    let old_tip = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    let old_series = stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]);
    assert!(old_series.lines().any(|name| name == lower), "{old_series}");
    fixture.write_file("shared.txt", "lower updated\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(
        !fixture
            .forkctl(&["patch", "refresh", "--rewrite-below"])
            .status
            .success()
    );

    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), old_tip);
    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]),
        old_series
    );
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn operation_abort_restores_exact_old_stack_before_clearing_journal() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let old_tip = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    let old_series = stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]);
    advance_upstream(&fixture.repo, "upstream v2\n");
    fixture.forkctl_ok(&["rebase", "--onto", "refs/heads/main"]);
    assert_ne!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), old_tip);

    fixture.forkctl_ok(&["operation", "abort", "--dry-run"]);
    assert_ne!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), old_tip);
    let unconfirmed = fixture.forkctl(&["--format", "json", "operation", "abort"]);
    assert!(!unconfirmed.status.success());
    let unconfirmed: serde_json::Value = serde_json::from_slice(&unconfirmed.stdout).unwrap();
    assert_eq!(unconfirmed["error"]["code"], "invalid_request");

    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), old_tip);
    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]),
        old_series
    );
    fixture.forkctl_ok(&["check"]);
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
}

#[test]
fn active_patch_commands_and_abort_fail_before_mutating_an_operation() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let old_tip = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    advance_upstream(&fixture.repo, "upstream v2\n");
    fixture.forkctl_ok(&["rebase", "--onto", "refs/heads/main"]);

    let new_tip = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    let operation_path = fixture.git_private_path("forkctl/operation.json");
    let operation_before = fs::read(&operation_path).unwrap();
    let active_path = fixture.git_private_path("forkctl/active.json");

    let create = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "create",
        "blocked",
        "--layer",
        "tooling",
        "--purpose",
        "Must not be created during an operation.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "The operation completes.",
        "--scope",
        "blocked.txt",
    ]);
    assert!(!create.status.success());
    let create: serde_json::Value = serde_json::from_slice(&create.stdout).unwrap();
    assert_eq!(create["error"]["code"], "operation_in_progress");

    let select = fixture.forkctl(&["--format", "json", "patch", "select", "fork-tooling"]);
    assert!(!select.status.success());
    let select: serde_json::Value = serde_json::from_slice(&select.stdout).unwrap();
    assert_eq!(select["error"]["code"], "operation_in_progress");
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), new_tip);
    assert_eq!(fs::read(&operation_path).unwrap(), operation_before);
    assert!(!active_path.exists());

    let active_json = serde_json::to_string_pretty(&serde_json::json!({
        "mode": "existing",
        "patch": "fork-tooling"
    }))
    .unwrap();
    fixture.write_git_private("forkctl/active.json", &active_json);

    let abort = fixture.forkctl(&["--format", "json", "operation", "abort", "--yes"]);
    assert!(!abort.status.success());
    let abort: serde_json::Value = serde_json::from_slice(&abort.stdout).unwrap();
    assert_eq!(abort["error"]["code"], "active_patch_exists");
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), new_tip);
    assert_eq!(fs::read(&operation_path).unwrap(), operation_before);
    assert!(active_path.is_file());

    fs::remove_file(active_path).unwrap();
    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), old_tip);
    assert!(!operation_path.exists());
}

#[test]
fn operation_rejects_deleted_and_substituted_recovery_tags() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_upstream(&fixture.repo, "upstream v2\n");
    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let tag = response["result"]["recovery_tag"].as_str().unwrap();
    let tag_object = response["result"]["recovery_tag_object"].as_str().unwrap();
    let old_tip = response["result"]["old_tip"].as_str().unwrap();
    let tag_ref = format!("refs/tags/{tag}");

    git_ok_dynamic(&fixture.repo, &["update-ref", "-d", &tag_ref]);
    assert!(!fixture.forkctl(&["check"]).status.success());

    git_ok_dynamic(&fixture.repo, &["update-ref", &tag_ref, old_tip]);
    assert!(!fixture.forkctl(&["check"]).status.success());

    git_ok_dynamic(&fixture.repo, &["update-ref", "-d", &tag_ref]);
    git_ok_dynamic(
        &fixture.repo,
        &["tag", "-a", "-m", "wrong recovery", tag, "HEAD"],
    );
    assert!(!fixture.forkctl(&["check"]).status.success());

    git_ok_dynamic(&fixture.repo, &["update-ref", &tag_ref, tag_object]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn recovery_commands_survive_an_unreadable_tracked_manifest() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", "lower"]);
    fixture.write_file("shared.txt", "lower updated\n");
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(
        !fixture
            .forkctl(&["patch", "refresh", "--rewrite-below"])
            .status
            .success()
    );

    fixture.write_file(
        "patches/fork.yaml",
        indoc! {"
            <<<<<<< HEAD
            conflict
            =======
            markers
            >>>>>>> theirs
        "},
    );

    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["operation"]["command"], "patch_refresh");
    fixture.forkctl_ok(&["--format", "json", "status"]);
    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    assert_eq!(status["result"]["active_patch"]["patch"], "lower");
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn repository_input_limits_apply_and_warn_when_loosened() {
    let fixture = Fixture::new();
    // Keep the file out of the worktree check, which runs before the manifest
    // is read.
    fixture.append_git_exclude(".config/input.yaml");

    fixture.write_file(
        ".config/input.yaml",
        indoc! {"
            limits:
              max_depth: 128
        "},
    );
    for _ in 0..2 {
        let output = fixture.forkctl(&["--format", "json", "status"]);
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "forkctl: warning: .config/input.yaml raises max_depth to 128, above the default 64\n"
        );
    }

    fixture.write_file(
        ".config/input.yaml",
        indoc! {"
            limits:
              max_depth: 2
        "},
    );
    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    assert_eq!(check.stderr, b"");
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "manifest_invalid");
    insta::with_settings!({
        filters => vec![(r"[^\s]*/consumer/", "<repository>/")],
        omit_expression => true,
    }, {
        insta::assert_snapshot!(
            "input_limits_max_depth_exceeded",
            check["error"]["message"].as_str().unwrap()
        );
    });

    fixture.write_file(
        ".config/input.yaml",
        indoc! {"
            limits:
              max_widgets: 1
        "},
    );
    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "manifest_invalid");
    insta::with_settings!({
        filters => vec![(r"[^\s]*/consumer/", "<repository>/")],
        omit_expression => true,
    }, {
        insta::assert_snapshot!(
            "input_limits_unknown_field",
            check["error"]["message"].as_str().unwrap()
        );
    });
    // An absent manifest is not blocked, so bootstrap does not blame the limits
    // file.
    let init = fixture.forkctl(&[
        "--format",
        "json",
        "--manifest",
        "patches/absent.yaml",
        "init",
    ]);
    let init: serde_json::Value = serde_json::from_slice(&init.stdout).unwrap();
    assert_eq!(init["error"]["code"], "invalid_request", "{init}");
    assert_eq!(
        init["error"]["message"], "--upstream-remote is required",
        "{init}"
    );
}

#[test]
fn invalid_tracked_manifest_never_bootstraps_a_replacement() {
    let fixture = Fixture::new();
    fixture.write_file("patches/fork.yaml", "not: [valid\n");

    let init = fixture.forkctl(&["--format", "json", "init"]);
    assert!(!init.status.success());
    let init: serde_json::Value = serde_json::from_slice(&init.stdout).unwrap();
    assert_eq!(init["error"]["code"], "manifest_invalid");

    git_ok(&fixture.repo, ["add", "patches/fork.yaml"]);
    git_ok(&fixture.repo, ["stash"]);
    fixture.write_file("patches/fork.yaml", "not: [valid\n");
    git_ok(&fixture.repo, ["add", "patches/fork.yaml"]);
    stg_ok_dynamic(&fixture.repo, &["refresh", "--index"]);
    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "manifest_invalid");
}
