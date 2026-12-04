//! Real `git` and `stg` lifecycles in private sandboxes.

mod support;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::{env, fs};

use ctl_core::input::Input;
use support::{Fixture, git_ok, isolated_command};

#[test]
fn bootstrap_and_fresh_clone_hydration_are_idempotent() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&["check"]);
    assert_eq!(
        stg_capture(&fixture.repo, ["series", "--all", "--no-prefix"]),
        "fork-tooling"
    );
    fixture.forkctl_ok(&["init"]);
    let manifest = read_manifest_value(&fixture.repo.join("patches/fork.yaml"));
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
    fs::write(fixture.repo.join("source.txt"), "downstream\n").unwrap();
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
    let snap_dir = fixture.repo.join(".git/forkctl/workspace");
    fs::create_dir_all(&snap_dir).unwrap();
    fs::write(snap_dir.join("mise.toml"), "min_version = \"2026.7.7\"\n").unwrap();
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
    fs::write(fixture.repo.join("shared.txt"), "lower updated\n").unwrap();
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
    let stale = fixture.repo.join("patches/downstream/9999-stale.patch");
    fs::create_dir_all(stale.parent().unwrap()).unwrap();
    fs::write(&stale, "stale generated evidence\n").unwrap();
    git_ok(
        &fixture.repo,
        ["add", "patches/downstream/9999-stale.patch"],
    );
    let refresh = isolated_command(&fixture.repo, "stg")
        .args(["refresh", "--patch", "fork-tooling", "--index"])
        .output()
        .unwrap();
    assert!(
        refresh.status.success(),
        "{}",
        String::from_utf8_lossy(&refresh.stderr)
    );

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
    let manifest = read_manifest_value(&fixture.repo.join("patches/fork.yaml"));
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
    let manifest = read_manifest_value(&fixture.repo.join("patches/fork.yaml"));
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

const MANIFEST_COMMENT: &str = "# owned by the platform team\n";

fn add_manifest_comment(fixture: &Fixture) {
    let path = fixture.repo.join("patches/fork.yaml");
    let manifest = fs::read_to_string(&path).unwrap();
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    assert!(manifest.contains("\ndownstream:\n"), "{manifest}");
    fs::write(
        &path,
        manifest.replacen(
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "\ndownstream:\n",
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            &format!("\n{MANIFEST_COMMENT}downstream:\n"),
            1,
        ),
    )
    .unwrap();
    fixture.forkctl_ok(&["patch", "select", "fork-tooling"]);
    git_ok(&fixture.repo, ["add", "patches/fork.yaml"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    assert_manifest_comment(fixture);
}

fn assert_manifest_comment(fixture: &Fixture) {
    let manifest = fs::read_to_string(fixture.repo.join("patches/fork.yaml")).unwrap();
    assert!(
        manifest.contains(&format!("{MANIFEST_COMMENT}downstream:\n")),
        "{manifest}"
    );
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
    fs::write(fixture.repo.join("README.md"), "outside\n").unwrap();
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
    let manifest = read_manifest_value(&manifest_path);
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
    let current = fs::read_to_string(&manifest_path).unwrap();
    let ledger = fs::read_to_string(&ledger_path).unwrap();

    // Commit the same stack as forkctl 0.0.48 wrote it.
    let earlier = schema_1_text(&current);
    assert_ne!(earlier, current);
    fs::write(&manifest_path, &earlier).unwrap();
    fs::write(
        &ledger_path,
        ledger.replacen("| Order | Patch | Layer |", "| Order | Patch | Kind |", 1),
    )
    .unwrap();
    git_ok(&fixture.repo, ["add", "patches/fork.yaml", "PATCHES.md"]);
    capture(
        &fixture.repo,
        "stg",
        &["refresh", "--patch", "fork-tooling", "--index"],
    );

    let status = fixture.forkctl(&["--format", "json", "status"]);
    assert!(!status.status.success());
    let status: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["error"]["code"], "manifest_invalid", "{status}");
    let message = status["error"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("no error message: {status}"));
    assert!(message.contains("mise run fork upgrade"), "{status}");

    let operation = fixture.repo.join(git_capture_dynamic(
        &fixture.repo,
        &["rev-parse", "--git-path", "forkctl/operation.json"],
    ));
    fs::write(&operation, "{}\n").unwrap();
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
    let ledger_path = fixture.repo.join("PATCHES.md");
    let current = fs::read_to_string(&manifest_path).unwrap();
    let ledger = fs::read_to_string(&ledger_path).unwrap();
    fs::write(&manifest_path, schema_1_text(&current)).unwrap();
    fs::write(
        &ledger_path,
        ledger.replacen("| Order | Patch | Layer |", "| Order | Patch | Kind |", 1),
    )
    .unwrap();
    git_ok(&fixture.repo, ["add", "patches/fork.yaml", "PATCHES.md"]);
    capture(
        &fixture.repo,
        "stg",
        &["refresh", "--patch", "fork-tooling", "--index"],
    );

    // The hook fails the bookkeeping refresh after the rewrite is on disk.
    let hook = fixture.repo.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    make_executable(&hook);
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
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    create_source_patch(&fixture, "kept-feature", "kept.txt", "kept\n");
    let manifest_path = fixture.repo.join("patches/fork.yaml");
    let ledger_path = fixture.repo.join("PATCHES.md");
    let current = fs::read_to_string(&manifest_path).unwrap();
    let ledger = fs::read_to_string(&ledger_path).unwrap();
    let earlier = schema_1_text(&current);
    fs::write(&manifest_path, &earlier).unwrap();
    fs::write(
        &ledger_path,
        ledger.replacen("| Order | Patch | Layer |", "| Order | Patch | Kind |", 1),
    )
    .unwrap();
    git_ok(&fixture.repo, ["add", "patches/fork.yaml", "PATCHES.md"]);
    capture(
        &fixture.repo,
        "stg",
        &["refresh", "--patch", "fork-tooling", "--index"],
    );

    // A read-only exports directory stops write_generated after the
    // manifest is written. Git tracks no directory mode, so the worktree
    // stays clean.
    let exports = fixture.repo.join("patches/downstream");
    fs::set_permissions(&exports, fs::Permissions::from_mode(0o555)).unwrap();
    assert!(
        fs::write(exports.join("probe"), "").is_err(),
        "the exports directory accepts writes; run this test as a user without root"
    );
    let failed = fixture.forkctl(&["--format", "json", "upgrade"]);
    fs::set_permissions(&exports, fs::Permissions::from_mode(0o755)).unwrap();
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

/// `text` as forkctl 0.0.48 wrote it: schema 1, and `kind` where schema 2
/// says `layer`, `type`, or `event`.
fn schema_1_text(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line == "schema: 2" {
                return "schema: 1".to_string();
            }
            let body = line.trim_start_matches(' ').trim_start_matches("- ");
            let prefix = &line[..line.len() - body.len()];
            for key in ["layer: ", "type: ", "event: "] {
                if let Some(value) = body.strip_prefix(key) {
                    return format!("{prefix}kind: {value}");
                }
            }
            line.to_string()
        })
        .flat_map(|line| [line, "\n".to_owned()])
        .collect()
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
    let operation = git_capture_dynamic(
        &fixture.repo,
        &["rev-parse", "--git-path", "forkctl/operation.json"],
    );
    assert!(!fixture.repo.join(operation).exists());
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
    let manifest = read_manifest_value(&fixture.repo.join("patches/fork.yaml"));
    assert!(
        manifest["patches"][1]["scope"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == ".github/workflows/release.yml")
    );
}

#[test]
fn lower_patch_refresh_conflict_can_continue_from_typed_journal() {
    let fixture = Fixture::new();
    add_manifest_comment(&fixture);
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", "lower"]);
    fs::write(fixture.repo.join("shared.txt"), "lower updated\n").unwrap();
    git_ok(&fixture.repo, ["add", "shared.txt"]);

    let refresh = fixture.forkctl(&["--format", "json", "patch", "refresh", "--rewrite-below"]);
    assert!(!refresh.status.success());
    let refresh: serde_json::Value = serde_json::from_slice(&refresh.stdout).unwrap();
    assert_eq!(refresh["error"]["code"], "subprocess_failed");

    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["operation"]["command"], "patch_refresh");
    assert_eq!(status["result"]["operation"]["phase"], "conflict");

    fs::write(fixture.repo.join("shared.txt"), "lower updated\n").unwrap();
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    let first_continue = fixture.forkctl(&["operation", "continue"]);
    assert!(!first_continue.status.success());
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(fixture.repo.join("shared.txt"), "lower updated\nupper\n").unwrap();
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
    fs::write(fixture.repo.join("shared.txt"), "lower updated\n").unwrap();
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(
        !fixture
            .forkctl(&["patch", "refresh", "--rewrite-below"])
            .status
            .success()
    );
    // An operation that an earlier forkctl started has no manifest.source
    // snapshot.
    let source = git_capture_dynamic(
        &fixture.repo,
        &["rev-parse", "--git-path", "forkctl/manifest.source"],
    );
    fs::remove_file(fixture.repo.join(source)).unwrap();

    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(!fixture.forkctl(&["operation", "continue"]).status.success());
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(fixture.repo.join("shared.txt"), "lower updated\nupper\n").unwrap();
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

    fs::write(fixture.repo.join("shared.txt"), "upper\n").unwrap();
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    let first_continue = fixture.forkctl(&["operation", "continue"]);
    assert!(!first_continue.status.success());
    fs::write(fixture.repo.join("shared.txt"), "lower\n").unwrap();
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
    fs::write(fixture.repo.join("shared.txt"), "lower updated\n").unwrap();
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
    fs::write(fixture.repo.join("shared.txt"), "lower updated\n").unwrap();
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
    let hook = fixture.repo.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "#!/bin/sh\nprintf 'formatted\\n' > hook.txt\ngit add hook.txt\n",
    )
    .unwrap();
    make_executable(&hook);
    fs::write(fixture.repo.join("hook.txt"), "raw\n").unwrap();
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
    let hook = fixture.repo.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&hook, "#!/bin/sh\nprintf 'locked\\n' > tool.lock\n").unwrap();
    make_executable(&hook);
    fs::write(fixture.repo.join("hook-lock.txt"), "downstream\n").unwrap();
    git_ok(&fixture.repo, ["add", "hook-lock.txt"]);

    let output = fixture.forkctl(&["--format", "json", "patch", "refresh"]);
    assert!(!output.status.success());
    let output: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output["error"]["code"], "dirty_worktree");
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    let operation = &status["result"]["operation"];
    assert_eq!(operation["phase"], "checking");
    let next = operation["next_actions"].to_string();
    assert!(next.contains("operation continue"), "{next}");
    assert!(next.contains("operation abort --yes"), "{next}");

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
    install_lockfile_rewrite_hook(&fixture);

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

/// Starts a source patch that owns `source.txt` and a tracked `tool.lock`,
/// stages both, and installs a pre-commit hook that rewrites `tool.lock`, as
/// `mise` rewrites `mise.lock` after a pin changes.
fn stage_tracked_lockfile_patch(fixture: &Fixture) {
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "locked-source",
        "--layer",
        "source",
        "--purpose",
        "Change source beside a lockfile.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream provides equivalent behavior.",
        "--scope",
        "source.txt",
        "--scope",
        "tool.lock",
    ]);
    fs::write(fixture.repo.join("source.txt"), "downstream\n").unwrap();
    fs::write(fixture.repo.join("tool.lock"), "old\n").unwrap();
    git_ok(&fixture.repo, ["add", "source.txt", "tool.lock"]);
    install_lockfile_rewrite_hook(fixture);
}

fn install_lockfile_rewrite_hook(fixture: &Fixture) {
    let hook = fixture.repo.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&hook, "#!/bin/sh\nprintf 'locked\\n' > tool.lock\n").unwrap();
    make_executable(&hook);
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
    let next = operation["next_actions"].to_string();
    assert!(next.contains("operation continue"), "{next}");
    assert!(next.contains("operation abort --yes"), "{next}");

    fs::remove_file(fixture.repo.join("tool.lock")).unwrap();
    fixture.forkctl_ok(&["operation", "continue"]);
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    let manifest = read_manifest_value(&fixture.repo.join("patches/fork.yaml"));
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
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    let operation = &status["result"]["operation"];
    assert_eq!(operation["phase"], "ready_to_publish");
    let next = operation["next_actions"].to_string();
    assert!(next.contains("publish"), "{next}");
    assert!(next.contains("operation abort --yes"), "{next}");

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

/// A pre-commit hook that leaves an untracked `tool.lock`, as a hook that
/// regenerates a lockfile does.
fn install_lockfile_hook(fixture: &Fixture) {
    let hook = fixture.repo.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&hook, "#!/bin/sh\nprintf 'locked\\n' > tool.lock\n").unwrap();
    make_executable(&hook);
}

/// Commits an export no patch produces into the bookkeeping patch, so the
/// stack fails `check` the way it does when an older forkctl wrote its
/// generated documents.
fn commit_stale_export(fixture: &Fixture) {
    let stale = fixture.repo.join("patches/downstream/9999-stale.patch");
    fs::create_dir_all(stale.parent().unwrap()).unwrap();
    fs::write(&stale, "stale generated evidence\n").unwrap();
    git_ok(
        &fixture.repo,
        ["add", "patches/downstream/9999-stale.patch"],
    );
    let refresh = isolated_command(&fixture.repo, "stg")
        .args(["refresh", "--patch", "fork-tooling", "--index"])
        .output()
        .unwrap();
    assert!(
        refresh.status.success(),
        "{}",
        String::from_utf8_lossy(&refresh.stderr)
    );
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
    let hook = fixture.repo.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        format!(
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "#!/bin/sh\nexec '{}' --manifest patches/fork.yaml check -s >/dev/null\n",
            env!("CARGO_BIN_EXE_forkctl")
        ),
    )
    .unwrap();
    make_executable(&hook);
    fs::write(fixture.repo.join("hook-check.txt"), "downstream\n").unwrap();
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
    fs::write(fixture.repo.join("source.txt"), "downstream\n").unwrap();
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
fn hook_exported_git_environment_does_not_contaminate_nested_clone() {
    let fixture = Fixture::new();
    let git_dir = git_capture(&fixture.repo, ["rev-parse", "--git-dir"]);
    let output = support::forkctl_command(&fixture.repo)
        .args(["--manifest", "patches/fork.yaml", "check"])
        .env("GIT_DIR", fixture.repo.join(git_dir))
        .env("GIT_WORK_TREE", &fixture.repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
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
fn rebase_publish_and_fresh_clone_hydrate_exact_recovery() {
    let fixture = Fixture::new();
    add_manifest_comment(&fixture);
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_upstream(&fixture.repo, "upstream v2\n");
    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    assert_manifest_comment(&fixture);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let recovery = response["result"]["recovery_tag"].as_str().unwrap();
    fixture.forkctl_ok(&["publish"]);
    let remote = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "origin"]);
    let clone = fixture.repo.parent().unwrap().join("fresh-clone");
    git_ok(
        fixture.repo.parent().unwrap(),
        ["clone", "--quiet", remote.as_str(), clone.to_str().unwrap()],
    );
    git_ok(&clone, ["config", "user.name", "Forkctl Test"]);
    git_ok(&clone, ["config", "user.email", "forkctl@example.com"]);
    let output = support::forkctl_command(&clone)
        .args(["--manifest", "patches/fork.yaml", "init"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_ne!(
        git_capture_dynamic(&clone, &["tag", "--list", recovery]),
        ""
    );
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
    let operation_relative = git_capture_dynamic(
        &fixture.repo,
        &["rev-parse", "--git-path", "forkctl/operation.json"],
    );
    let operation_path = fixture.repo.join(operation_relative);
    let operation_before = fs::read(&operation_path).unwrap();
    let active_relative = git_capture_dynamic(
        &fixture.repo,
        &["rev-parse", "--git-path", "forkctl/active.json"],
    );
    let active_path = fixture.repo.join(active_relative);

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

    fs::write(
        &active_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "mode": "existing",
            "patch": "fork-tooling"
        }))
        .unwrap(),
    )
    .unwrap();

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
fn publish_rejects_stale_lease_without_partial_refs() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_upstream(&fixture.repo, "upstream v2\n");
    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let tag = response["result"]["recovery_tag"].as_str().unwrap();
    advance_downstream(&fixture.repo, "remote advanced\n");
    let remote_before =
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]);

    let publish = fixture.forkctl(&["--format", "json", "publish"]);
    assert!(!publish.status.success());
    let publish: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(publish["error"]["code"], "remote_advanced");
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        remote_before
    );
    assert_eq!(
        git_capture_dynamic(
            &fixture.repo,
            &["ls-remote", "origin", &format!("refs/tags/{tag}")]
        ),
        ""
    );
    assert_operation_present(&fixture);
}

#[test]
fn publish_retry_verifies_completed_remote_refs_and_cleans_local_operation() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "optional-feature", "optional.txt", "enabled\n");
    create_source_patch(&fixture, "later-feature", "later.txt", "later\n");
    fixture.forkctl_ok(&["publish"]);
    let remote_before =
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
    let response = fixture.forkctl_ok(&[
        "--format",
        "json",
        "patch",
        "disable",
        "optional-feature",
        "--reason",
        "Not needed in this host",
    ]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let tag = response["result"]["recovery_tag"].as_str().unwrap();
    let tag_ref = format!("refs/tags/{tag}");
    let tag_object = git_capture_dynamic(&fixture.repo, &["rev-parse", &tag_ref]);
    let lease = format!("--force-with-lease=refs/heads/main:{remote_before}");
    let tag_refspec = format!("{tag_ref}:{tag_ref}");

    git_ok_dynamic(
        &fixture.repo,
        &[
            "push",
            "--atomic",
            &lease,
            "origin",
            &tag_refspec,
            "HEAD:refs/heads/main",
        ],
    );
    assert_operation_present(&fixture);

    let retry = fixture.forkctl_ok(&["--format", "json", "publish"]);
    let retry: serde_json::Value = serde_json::from_str(&retry).unwrap();
    assert_eq!(retry["result"]["already_published"], true);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", &tag_ref])
            .split_whitespace()
            .next()
            .unwrap(),
        tag_object
    );
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    let snapshot = git_capture_dynamic(
        &fixture.repo,
        &["rev-parse", "--git-path", "forkctl/manifest.json"],
    );
    let snapshot = PathBuf::from(snapshot);
    let snapshot = if snapshot.is_absolute() {
        snapshot
    } else {
        fixture.repo.join(snapshot)
    };
    assert!(!snapshot.exists());
}

#[test]
fn publish_repairs_branch_only_update_with_missing_recovery_evidence() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_upstream(&fixture.repo, "upstream v2\n");
    let remote_before =
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let tag = response["result"]["recovery_tag"].as_str().unwrap();
    let tag_ref = format!("refs/tags/{tag}");
    let lease = format!("--force-with-lease=refs/heads/main:{remote_before}");

    git_ok_dynamic(
        &fixture.repo,
        &["push", &lease, "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", &tag_ref]),
        ""
    );

    let repair = fixture.forkctl_ok(&["--format", "json", "publish"]);
    let repair: serde_json::Value = serde_json::from_str(&repair).unwrap();
    assert_eq!(repair["result"]["already_published"], false);
    let recoveries = repair["result"]["recovery_tags"].as_array().unwrap();
    assert_eq!(recoveries.len(), 2);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", &tag_ref])
            .split_whitespace()
            .next()
            .unwrap(),
        response["result"]["recovery_tag_object"].as_str().unwrap()
    );
    assert!(recoveries.iter().any(|recovery| {
        let tag = recovery.as_str().unwrap().split(" -> ").next().unwrap();
        git_capture_dynamic(
            &fixture.repo,
            &["rev-parse", &format!("refs/tags/{tag}^{{commit}}")],
        ) == remote_before
    }));
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
}

#[test]
fn publish_rejects_conflicting_remote_recovery_tag() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_upstream(&fixture.repo, "upstream v2\n");
    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let tag = response["result"]["recovery_tag"].as_str().unwrap();
    git_ok_dynamic(
        &fixture.repo,
        &["push", "origin", &format!("HEAD:refs/tags/{tag}")],
    );

    let publish = fixture.forkctl(&["--format", "json", "publish"]);
    assert!(!publish.status.success());
    let publish: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(publish["error"]["code"], "publication_rejected");
    assert_operation_present(&fixture);
}

#[test]
fn publish_preserves_refs_when_remote_policy_rejects_atomic_push() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_upstream(&fixture.repo, "upstream v2\n");
    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let tag = response["result"]["recovery_tag"].as_str().unwrap();
    let remote = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "origin"]);
    let hook = Path::new(&remote).join("hooks/pre-receive");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "#!/bin/sh\necho 'protected branch policy' >&2\nexit 1\n",
    )
    .unwrap();
    make_executable(&hook);
    let branch_before =
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]);

    let publish = fixture.forkctl(&["--format", "json", "publish"]);
    assert!(!publish.status.success());
    let publish: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(publish["error"]["code"], "publication_rejected");
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        branch_before
    );
    assert_eq!(
        git_capture_dynamic(
            &fixture.repo,
            &["ls-remote", "origin", &format!("refs/tags/{tag}")]
        ),
        ""
    );
    assert_operation_present(&fixture);
}

#[test]
fn publish_has_no_fallback_when_remote_lacks_atomic_push() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_upstream(&fixture.repo, "upstream v2\n");
    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    let tag = response["result"]["recovery_tag"].as_str().unwrap();
    let remote = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "origin"]);
    git_ok_dynamic(
        &fixture.repo,
        &[
            "--git-dir",
            &remote,
            "config",
            "receive.advertiseAtomic",
            "false",
        ],
    );
    let branch_before =
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]);

    let publish = fixture.forkctl(&["--format", "json", "publish"]);
    assert!(!publish.status.success());
    let publish: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(publish["error"]["code"], "publication_rejected");
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        branch_before
    );
    assert_eq!(
        git_capture_dynamic(
            &fixture.repo,
            &["ls-remote", "origin", &format!("refs/tags/{tag}")]
        ),
        ""
    );
    assert_operation_present(&fixture);
}

#[test]
fn pretty_publish_streams_pre_push_output_and_json_does_not() {
    let fixture = Fixture::new();
    let hook = fixture.repo.join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&hook, "#!/bin/sh\necho FORKCTL_HOOK_STREAM\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&hook).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook, permissions).unwrap();
    }

    let pretty = fixture.forkctl(&["--format", "pretty", "publish"]);
    assert!(
        pretty.status.success(),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "pretty publish failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pretty.stdout),
        String::from_utf8_lossy(&pretty.stderr)
    );
    assert!(
        String::from_utf8_lossy(&pretty.stderr).contains("FORKCTL_HOOK_STREAM"),
        "pretty publish must stream hook output to stderr: {}",
        String::from_utf8_lossy(&pretty.stderr)
    );

    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let json = fixture.forkctl(&["--format", "json", "publish"]);
    assert!(
        json.status.success(),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "json publish failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&json.stdout),
        String::from_utf8_lossy(&json.stderr)
    );
    assert!(
        json.stderr.is_empty(),
        "json publish must keep stderr empty, got: {}",
        String::from_utf8_lossy(&json.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&json.stdout).contains("FORKCTL_HOOK_STREAM"),
        "json stdout must not contain hook output"
    );
}

#[test]
fn patch_work_publishes_under_an_exact_lease_with_recovery() {
    let fixture = Fixture::new();
    let bootstrap = fixture.forkctl_ok(&["--format", "json", "publish"]);
    let bootstrap: serde_json::Value = serde_json::from_str(&bootstrap).unwrap();
    assert_eq!(bootstrap["result"]["fast_forward"], true);
    assert_eq!(bootstrap["result"]["already_published"], false);
    assert_eq!(
        bootstrap["result"]["recovery_tags"]
            .as_array()
            .unwrap()
            .as_slice(),
        <&[serde_json::Value]>::default()
    );

    let published_base = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let head = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    assert_ne!(head, published_base);

    let publish = fixture.forkctl_ok(&["--format", "json", "publish"]);
    let publish: serde_json::Value = serde_json::from_str(&publish).unwrap();
    assert_eq!(publish["result"]["already_published"], false);
    assert_eq!(publish["result"]["fast_forward"], false);
    assert_eq!(publish["result"]["expected_lease"], published_base);
    let recovery = publish["result"]["recovery_tags"].as_array().unwrap();
    assert_eq!(recovery.len(), 1);
    let tag = recovery[0]
        .as_str()
        .unwrap()
        .split(" -> ")
        .next()
        .unwrap()
        .to_string();

    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        head
    );
    assert_eq!(
        git_capture_dynamic(
            &fixture.repo,
            &["rev-parse", &format!("refs/tags/{tag}^{{commit}}")]
        ),
        published_base,
        "publication recovery tag must preserve the overwritten remote tip"
    );
    assert!(
        !git_capture_dynamic(
            &fixture.repo,
            &["ls-remote", "origin", &format!("refs/tags/{tag}")]
        )
        .is_empty(),
        "publication recovery tag must be published"
    );

    let again = fixture.forkctl_ok(&["--format", "json", "publish"]);
    let again: serde_json::Value = serde_json::from_str(&again).unwrap();
    assert_eq!(again["result"]["already_published"], true);
}

#[test]
fn patch_work_rewrite_refuses_an_unfetched_remote_advance() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&["publish"]);
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_downstream(&fixture.repo, "remote advanced\n");
    let remote_before =
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]);

    let publish = fixture.forkctl(&["--format", "json", "publish"]);
    assert!(!publish.status.success());
    let publish: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(publish["error"]["code"], "remote_advanced");
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        remote_before
    );
}

#[test]
fn patch_work_append_refuses_an_unfetched_remote_advance() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&["publish"]);
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    advance_downstream(&fixture.repo, "remote advanced\n");
    let remote_before =
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]);

    let publish = fixture.forkctl(&["--format", "json", "publish", "--append"]);
    assert!(!publish.status.success());
    let publish: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(publish["error"]["code"], "remote_advanced");
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        remote_before
    );
}

#[test]
fn recovery_commands_survive_an_unreadable_tracked_manifest() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "lower", "shared.txt", "lower\n");
    create_source_patch(&fixture, "upper", "shared.txt", "upper\n");
    fixture.forkctl_ok(&["patch", "select", "lower"]);
    fs::write(fixture.repo.join("shared.txt"), "lower updated\n").unwrap();
    git_ok(&fixture.repo, ["add", "shared.txt"]);
    assert!(
        !fixture
            .forkctl(&["patch", "refresh", "--rewrite-below"])
            .status
            .success()
    );

    fs::create_dir_all(fixture.repo.join("patches")).unwrap();
    fs::write(
        fixture.repo.join("patches/fork.yaml"),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "<<<<<<< HEAD\nconflict\n=======\nmarkers\n>>>>>>> theirs\n",
    )
    .unwrap();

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
    fs::create_dir_all(fixture.repo.join(".config")).unwrap();
    let limits = fixture.repo.join(".config/input.yaml");
    // Keep the file out of the worktree check, which runs before the manifest
    // is read.
    let exclude = git_capture_dynamic(&fixture.repo, &["rev-parse", "--git-path", "info/exclude"]);
    let exclude = fixture.repo.join(exclude);
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    let mut excluded = fs::read_to_string(&exclude).unwrap_or_default();
    excluded.push_str(".config/input.yaml\n");
    fs::write(&exclude, excluded).unwrap();

    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&limits, "limits:\n  max_depth: 128\n").unwrap();
    for _ in 0..2 {
        let output = fixture.forkctl(&["--format", "json", "status"]);
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "forkctl: warning: .config/input.yaml raises max_depth to 128, above the default 64\n"
        );
    }

    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&limits, "limits:\n  max_depth: 2\n").unwrap();
    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    assert_eq!(check.stderr, b"");
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "manifest_invalid");
    assert!(
        check["error"]["message"]
            .as_str()
            .unwrap()
            .contains("max_depth"),
        "{check}"
    );

    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&limits, "limits:\n  max_widgets: 1\n").unwrap();
    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "manifest_invalid");
    assert!(
        check["error"]["message"]
            .as_str()
            .unwrap()
            .contains(".config/input.yaml"),
        "{check}"
    );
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
    assert!(
        !init["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains(".config/input.yaml"),
        "{init}"
    );
}

#[test]
fn invalid_tracked_manifest_never_bootstraps_a_replacement() {
    let fixture = Fixture::new();
    fs::write(fixture.repo.join("patches/fork.yaml"), "not: [valid\n").unwrap();

    let init = fixture.forkctl(&["--format", "json", "init"]);
    assert!(!init.status.success());
    let init: serde_json::Value = serde_json::from_slice(&init.stdout).unwrap();
    assert_eq!(init["error"]["code"], "manifest_invalid");

    git_ok(&fixture.repo, ["add", "patches/fork.yaml"]);
    git_ok(&fixture.repo, ["stash"]);
    fs::write(fixture.repo.join("patches/fork.yaml"), "not: [valid\n").unwrap();
    git_ok(&fixture.repo, ["add", "patches/fork.yaml"]);
    stg_ok_dynamic(&fixture.repo, &["refresh", "--index"]);
    let check = fixture.forkctl(&["--format", "json", "check"]);
    assert!(!check.status.success());
    let check: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["error"]["code"], "manifest_invalid");
}

fn assert_operation_present(fixture: &Fixture) {
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_object());
}

fn create_source_patch(fixture: &Fixture, name: &str, path: &str, contents: &str) {
    fixture.forkctl_ok(&[
        "patch",
        "create",
        name,
        "--layer",
        "source",
        "--purpose",
        "Change downstream source.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream provides equivalent behavior.",
        "--scope",
        path,
    ]);
    fs::write(fixture.repo.join(path), contents).unwrap();
    git_ok(&fixture.repo, ["add", path]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
}

fn advance_upstream(repo: &Path, contents: &str) {
    let upstream = git_capture_dynamic(repo, &["remote", "get-url", "upstream"]);
    let work = repo.parent().unwrap().join("advance-upstream");
    git_ok(
        repo.parent().unwrap(),
        [
            "clone",
            "--quiet",
            upstream.as_str(),
            work.to_str().unwrap(),
        ],
    );
    git_ok(&work, ["config", "user.name", "Forkctl Test"]);
    git_ok(&work, ["config", "user.email", "forkctl@example.com"]);
    fs::write(work.join("upstream.txt"), contents).unwrap();
    git_ok(&work, ["add", "upstream.txt"]);
    git_ok(&work, ["commit", "--quiet", "-m", "upstream v2"]);
    git_ok(&work, ["push", "--quiet", "origin", "main"]);
}

fn advance_downstream(repo: &Path, contents: &str) {
    let downstream = git_capture_dynamic(repo, &["remote", "get-url", "origin"]);
    let work = repo.parent().unwrap().join("advance-downstream");
    git_ok(
        repo.parent().unwrap(),
        [
            "clone",
            "--quiet",
            downstream.as_str(),
            work.to_str().unwrap(),
        ],
    );
    git_ok(&work, ["config", "user.name", "Forkctl Test"]);
    git_ok(&work, ["config", "user.email", "forkctl@example.com"]);
    fs::write(work.join("remote.txt"), contents).unwrap();
    git_ok(&work, ["add", "remote.txt"]);
    git_ok(&work, ["commit", "--quiet", "-m", "remote advance"]);
    git_ok(&work, ["push", "--quiet", "origin", "main"]);
}

fn git_capture_dynamic(repo: &Path, args: &[&str]) -> String {
    capture(repo, "git", args)
}

fn git_ok_dynamic(repo: &Path, args: &[&str]) {
    let output = support::isolated_command(repo, "git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "git {args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn capture(repo: &Path, program: &str, args: &[&str]) -> String {
    let output = support::isolated_command(repo, program)
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn stg_capture(repo: &Path, args: [&str; 3]) -> String {
    capture(repo, "stg", &args)
}

fn stg_top_commit(repo: &Path) -> String {
    let top = capture(repo, "stg", &["top"]);
    capture(repo, "stg", &["id", &top])
}

fn stg_ok_dynamic(repo: &Path, args: &[&str]) {
    let output = support::isolated_command(repo, "stg")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stg {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_capture(repo: &Path, args: [&str; 2]) -> String {
    capture(repo, "git", &args)
}

fn read_manifest_value(path: &Path) -> serde_json::Value {
    let contents = fs::read_to_string(path).unwrap();
    Input::new(path.display().to_string(), contents)
        .parse()
        .unwrap()
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

#[test]
fn rebase_records_replay_path_changes_without_claiming_cause() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "two-file-change",
        "--layer",
        "source",
        "--purpose",
        "Change downstream source.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream provides equivalent behavior.",
        "--scope",
        "kept.txt",
        "--scope",
        "shared.txt",
    ]);
    fs::write(fixture.repo.join("kept.txt"), "downstream only\n").unwrap();
    fs::write(fixture.repo.join("shared.txt"), "shared content\n").unwrap();
    git_ok(&fixture.repo, ["add", "kept.txt", "shared.txt"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);

    let upstream = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "upstream"]);
    let work = fixture.repo.parent().unwrap().join("absorb-upstream");
    git_ok(
        fixture.repo.parent().unwrap(),
        [
            "clone",
            "--quiet",
            upstream.as_str(),
            work.to_str().unwrap(),
        ],
    );
    git_ok(&work, ["config", "user.name", "Forkctl Test"]);
    git_ok(&work, ["config", "user.email", "forkctl@example.com"]);
    fs::write(work.join("shared.txt"), "shared content\n").unwrap();
    git_ok(&work, ["add", "shared.txt"]);
    git_ok(&work, ["commit", "--quiet", "-m", "upstream adopts file"]);
    git_ok(&work, ["push", "--quiet", "origin", "main"]);

    let response = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(
        response["result"]["path_changed_patches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["two-file-change"]
    );
    let ledger = fs::read_to_string(fixture.repo.join("PATCHES.md")).unwrap();
    assert!(
        ledger.contains("replay path change") && ledger.contains("shared.txt"),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "ledger lacks replay path-change history:\n{ledger}"
    );
    let manifest = read_manifest_value(&fixture.repo.join("patches/fork.yaml"));
    let path_change = &manifest["history"][0]["path_changes"][0];
    assert_eq!(path_change["patch"], "two-file-change");
    assert_eq!(
        path_change["lost_paths"].as_array().unwrap(),
        &vec![serde_json::Value::from("shared.txt")]
    );
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn staged_check_reports_both_sides_of_a_rename() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "moving-change", "source.txt", "downstream\n");
    fixture.forkctl_ok(&[
        "patch",
        "edit",
        "moving-change",
        "--add-scope",
        "renamed.txt",
    ]);
    fixture.forkctl_ok(&["patch", "select", "moving-change"]);
    git_ok(&fixture.repo, ["mv", "source.txt", "renamed.txt"]);
    let staged = fixture.forkctl_ok(&["--format", "json", "check", "--staged"]);
    let staged: serde_json::Value = serde_json::from_str(&staged).unwrap();
    let checked = staged["result"]["checked_paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(checked, vec!["renamed.txt", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn declared_check_catches_an_upstream_case_the_patch_never_covered() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "guarded-spawn",
        "--layer",
        "source",
        "--purpose",
        "Route every terminal spawn through the downstream guard.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream guards terminal spawning.",
        "--scope",
        "crates/terminal/**",
        "--scope",
        "fork-rules/**",
        "--check",
        "unguarded-spawn=ast-grep scan --rule fork-rules/unguarded-spawn.yml {files}",
        "--check-glob",
        "unguarded-spawn=crates/**/*.rs",
    ]);
    fs::create_dir_all(fixture.repo.join("crates/terminal/src")).unwrap();
    fs::create_dir_all(fixture.repo.join("fork-rules")).unwrap();
    fs::write(
        fixture.repo.join("fork-rules/unguarded-spawn.yml"),
        r"id: unguarded-spawn
language: rust
severity: error
message: spawn_terminal bypasses the downstream guard
rule:
  all:
    - pattern: spawn_terminal($$$ARGS)
    - not:
        inside:
          kind: function_item
          has:
            field: name
            regex: ^spawn_terminal_guarded$
          stopBy: end
",
    )
    .unwrap();
    fs::write(
        fixture.repo.join("crates/terminal/src/guard.rs"),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "pub fn spawn_terminal_guarded(cmd: &str) -> u32 {\n    spawn_terminal(cmd)\n}\n\nfn spawn_terminal(cmd: &str) -> u32 {\n    cmd.len() as u32\n}\n",
    )
    .unwrap();
    git_ok(&fixture.repo, ["add", "crates", "fork-rules"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    let check = fixture.forkctl_ok(&["--format", "json", "check"]);
    let check: serde_json::Value = serde_json::from_str(&check).unwrap();
    assert_eq!(check["result"]["declared_checks"], 1);

    // Upstream later adds a caller in a crate the patch does not own and that
    // did not exist when the patch was written. The declared check must
    // still notice.
    let upstream = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "upstream"]);
    let work = fixture.repo.parent().unwrap().join("upstream-new-case");
    git_ok(
        fixture.repo.parent().unwrap(),
        [
            "clone",
            "--quiet",
            upstream.as_str(),
            work.to_str().unwrap(),
        ],
    );
    git_ok(&work, ["config", "user.name", "Forkctl Test"]);
    git_ok(&work, ["config", "user.email", "forkctl@example.com"]);
    fs::create_dir_all(work.join("crates/panes/src")).unwrap();
    fs::write(
        work.join("crates/panes/src/split.rs"),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "pub fn open_split() -> u32 {\n    spawn_terminal(\"zsh\")\n}\n",
    )
    .unwrap();
    git_ok(&work, ["add", "crates"]);
    git_ok(&work, ["commit", "--quiet", "-m", "upstream adds a caller"]);
    git_ok(&work, ["push", "--quiet", "origin", "main"]);

    let failed = fixture.forkctl(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    assert!(!failed.status.success());
    let failed: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failed["error"]["code"], "check_failed");
    let findings = failed["error"]["details"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["code"], "check_command_failed");
    assert_eq!(findings[0]["subject"], "guarded-spawn: unguarded-spawn");
    assert!(
        findings[0]["message"]
            .as_str()
            .unwrap()
            .contains("exited 1"),
        "unexpected finding: {findings:?}"
    );
}

#[test]
fn declared_check_defaults_to_the_declaring_patch_scope() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "scoped-default",
        "--layer",
        "source",
        "--purpose",
        "Check only the files this patch owns.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream owns the files.",
        "--scope",
        "owned/**",
        "--check",
        "owned-only=test \"$(echo {files})\" = owned/kept.txt",
        "--check",
        "wider=test \"$(echo {files} | wc -w)\" -eq 2",
        "--check-glob",
        "wider=**/*.txt",
    ]);
    fs::create_dir_all(fixture.repo.join("owned")).unwrap();
    fs::write(fixture.repo.join("owned/kept.txt"), "downstream\n").unwrap();
    git_ok(&fixture.repo, ["add", "owned"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    let check = fixture.forkctl_ok(&["--format", "json", "check"]);
    let check: serde_json::Value = serde_json::from_str(&check).unwrap();
    assert_eq!(check["result"]["declared_checks"], 2);
    let ledger = fs::read_to_string(fixture.repo.join("PATCHES.md")).unwrap();
    assert!(
        ledger.contains("| `scoped-default` | `owned-only` | stack | `owned/**` |"),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "ledger lacks the default-scope check row:\n{ledger}"
    );
}

#[test]
fn declared_checks_never_run_in_the_operator_worktree() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "isolated-checks",
        "--layer",
        "source",
        "--purpose",
        "Prove declared commands are isolated.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Checks are removed.",
        "--scope",
        "owned.txt",
        "--check",
        "stack-isolated=touch stack-leak.txt",
        "--check",
        "patch-isolated=touch patch-leak.txt",
        "--check-at",
        "patch-isolated=patch",
    ]);
    fs::write(fixture.repo.join("owned.txt"), "downstream\n").unwrap();
    git_ok(&fixture.repo, ["add", "owned.txt"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);

    assert!(!fixture.repo.join("stack-leak.txt").exists());
    assert!(!fixture.repo.join("patch-leak.txt").exists());
}

#[test]
fn layer_check_observes_only_its_own_patch_commit() {
    let fixture = Fixture::new();
    // The lower patch asserts that the higher patch's file is absent, which is
    // only true at its own layer. The same command would fail against the
    // fully applied stack.
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "lower",
        "--layer",
        "source",
        "--purpose",
        "Own the lower file.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream owns it.",
        "--scope",
        "lower.txt",
        "--check",
        "higher-absent=test ! -f higher.txt",
        "--check-at",
        "higher-absent=patch",
    ]);
    fs::write(fixture.repo.join("lower.txt"), "lower\n").unwrap();
    git_ok(&fixture.repo, ["add", "lower.txt"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    create_source_patch(&fixture, "higher", "higher.txt", "higher\n");
    fixture.forkctl_ok(&["check"]);

    // The same command evaluated against the applied stack fails, and because
    // `patch edit` runs the full check, the invalid declaration is rejected
    // at declaration time.
    let failed = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "edit",
        "lower",
        "--clear-checks",
        "--check",
        "higher-absent=test ! -f higher.txt",
    ]);
    assert!(!failed.status.success());
    let failed: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failed["error"]["code"], "check_failed");
    let findings = failed["error"]["details"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["code"], "check_command_failed");
    assert_eq!(findings[0]["subject"], "lower: higher-absent");
    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn declared_check_over_no_tracked_file_fails_as_stale() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let stale = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "edit",
        "source-change",
        "--check",
        "vanished=grep -q downstream {files}",
        "--check-glob",
        "vanished=vendor/**/*.rs",
    ]);
    assert!(!stale.status.success());
    let stale: serde_json::Value = serde_json::from_slice(&stale.stdout).unwrap();
    let findings = stale["error"]["details"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["code"], "check_glob_stale");
    assert!(
        findings[0]["message"]
            .as_str()
            .unwrap()
            .contains("would pass over nothing"),
        "unexpected finding: {findings:?}"
    );
    fixture.forkctl_ok(&["operation", "abort", "--yes"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn check_glob_naming_an_undeclared_check_is_rejected() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let rejected = fixture.forkctl(&[
        "patch",
        "edit",
        "source-change",
        "--check",
        "present=grep -q downstream {files}",
        "--check-glob",
        "typo=source.txt",
    ]);
    assert!(!rejected.status.success());
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("undeclared check: typo"),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn check_verifies_declared_trailers() {
    let fixture = Fixture::new();
    let ada = "Co-authored-by: Ada <ada@example.com>";
    let grace = "Co-authored-by: Grace <grace@example.com>";
    // A tooling patch has no export, so a rewritten message changes nothing
    // check compares besides the trailers.
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "credited",
        "--layer",
        "tooling",
        "--purpose",
        "Carry upstream code.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream merges the code.",
        "--scope",
        "credited.txt",
        "--trailer",
        "Co-authored-by=Ada <ada@example.com>",
        "--trailer",
        "Co-authored-by=Grace <grace@example.com>",
    ]);
    fs::write(fixture.repo.join("credited.txt"), "downstream\n").unwrap();
    git_ok(&fixture.repo, ["add", "credited.txt"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);

    let commit = capture(&fixture.repo, "stg", &["id", "credited"]);
    let message = git_capture_dynamic(&fixture.repo, &["log", "-1", "--format=%B", &commit]);
    let managed = [
        "credited",
        "",
        "Downstream-Reason: Carry upstream code.",
        "Upstream-Status: not-submitted",
        "Drop-When: Upstream merges the code.",
    ];
    assert_eq!(
        message.lines().collect::<Vec<_>>(),
        [managed.as_slice(), &[ada, grace]].concat()
    );
    let ledger = fs::read_to_string(fixture.repo.join("PATCHES.md")).unwrap();
    assert!(
        ledger.contains("| `credited` | `Co-authored-by` | `Grace <grace@example.com>` |"),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "ledger lacks the trailer row:\n{ledger}"
    );
    let show = fixture.forkctl_ok(&["--format", "json", "patch", "show", "credited"]);
    let show: serde_json::Value = serde_json::from_str(&show).unwrap();
    assert_eq!(
        show["result"]["patch"]["trailers"][1]["value"],
        "Grace <grace@example.com>"
    );

    let linus = "Co-authored-by: Linus <linus@example.com>";
    for (case, trailers) in [("missing", vec![ada]), ("extra", vec![ada, grace, linus])] {
        let rewritten = [managed.as_slice(), trailers.as_slice()]
            .concat()
            .join("\n");
        stg_ok_dynamic(
            &fixture.repo,
            &["edit", "credited", "--message", &rewritten],
        );
        let failed = fixture.forkctl(&["--format", "json", "check"]);
        assert!(!failed.status.success(), "{case} co-author passed check");
        let failed: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
        assert_eq!(failed["error"]["code"], "check_failed", "{case}: {failed}");
        let reason = failed["error"]["message"].as_str().unwrap();
        assert!(
            reason.contains("trailer Co-authored-by"),
            "{case}: {reason}"
        );
        stg_ok_dynamic(&fixture.repo, &["undo"]);
        fixture.forkctl_ok(&["check"]);
    }

    let signed = [
        managed.as_slice(),
        &[ada, grace, "Signed-off-by: Ada <ada@example.com>"],
    ]
    .concat()
    .join("\n");
    stg_ok_dynamic(&fixture.repo, &["edit", "credited", "--message", &signed]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn patch_edit_replaces_and_clears_trailers() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let refused = fixture.forkctl(&[
        "--format",
        "json",
        "patch",
        "edit",
        "source-change",
        "--trailer",
        "drop-when=never",
    ]);
    assert!(!refused.status.success());
    let refused: serde_json::Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(refused["error"]["code"], "invalid_request", "{refused}");

    fixture.forkctl_ok(&[
        "patch",
        "edit",
        "source-change",
        "--trailer",
        "Co-authored-by=Ada <ada@example.com>",
        "--trailer",
        "Co-authored-by=Grace <grace@example.com>",
    ]);
    assert_eq!(
        manifest_trailers(&fixture),
        serde_json::json!([
            {"key": "Co-authored-by", "value": "Ada <ada@example.com>"},
            {"key": "Co-authored-by", "value": "Grace <grace@example.com>"},
        ])
    );
    assert_eq!(
        co_authors(&fixture, "source-change"),
        ["Ada <ada@example.com>", "Grace <grace@example.com>"]
    );
    fixture.forkctl_ok(&["check"]);

    fixture.forkctl_ok(&[
        "patch",
        "edit",
        "source-change",
        "--trailer",
        "Co-authored-by=Linus <linus@example.com>",
    ]);
    assert_eq!(
        manifest_trailers(&fixture),
        serde_json::json!([{"key": "Co-authored-by", "value": "Linus <linus@example.com>"}])
    );
    assert_eq!(
        co_authors(&fixture, "source-change"),
        ["Linus <linus@example.com>"]
    );
    fixture.forkctl_ok(&["check"]);

    fixture.forkctl_ok(&["patch", "edit", "source-change", "--clear-trailers"]);
    assert!(manifest_trailers(&fixture).is_null());
    assert_eq!(co_authors(&fixture, "source-change"), Vec::<String>::new());
    fixture.forkctl_ok(&["check"]);
}

fn manifest_trailers(fixture: &Fixture) -> serde_json::Value {
    read_manifest_value(&fixture.repo.join("patches/fork.yaml"))["patches"][0]["trailers"].clone()
}

fn co_authors(fixture: &Fixture, patch: &str) -> Vec<String> {
    let commit = capture(&fixture.repo, "stg", &["id", patch]);
    git_capture_dynamic(
        &fixture.repo,
        &[
            "log",
            "-1",
            "--format=%(trailers:key=Co-authored-by,valueonly)",
            &commit,
        ],
    )
    .lines()
    .map(str::to_string)
    .collect()
}

#[test]
fn fixture_processes_use_private_home_git_config_and_templates() {
    let fixture = Fixture::new();
    let sandbox = fixture.repo.parent().unwrap().join(".forkctl-test-env");

    let environment = support::isolated_command(&fixture.repo, "sh")
        .args([
            "-c",
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "printf '%s\n%s\n%s\n%s\n' \"$HOME\" \"$XDG_CONFIG_HOME\" \"$LC_ALL\" \"$TZ\"",
        ])
        .output()
        .unwrap();
    assert!(environment.status.success());
    let values = String::from_utf8(environment.stdout).unwrap();
    let values = values.lines().collect::<Vec<_>>();
    assert_eq!(values[0], sandbox.join("home").to_str().unwrap());
    assert_eq!(values[1], sandbox.join("xdg-config").to_str().unwrap());
    assert_eq!(values[2], "C");
    assert_eq!(values[3], "UTC");

    let global = support::isolated_command(&fixture.repo, "git")
        .args(["config", "--global", "--list"])
        .output()
        .unwrap();
    assert!(global.status.success());
    assert!(global.stdout.is_empty(), "global Git config leaked");

    let hooks = fixture.repo.join(".git/hooks");
    assert!(
        !hooks.exists() || fs::read_dir(&hooks).unwrap().next().is_none(),
        "Git's host template directory populated fixture hooks"
    );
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
fn repository_publish_mode_defaults_to_rewrite_and_can_be_changed() {
    let fixture = Fixture::new();
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["publish_mode"], "rewrite");

    fixture.forkctl_ok(&["contract", "edit", "--publish-mode", "append"]);
    let status = fixture.forkctl_ok(&["--format", "json", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["result"]["publish_mode"], "append");
}

#[test]
fn publish_append_keeps_the_previous_tip_as_an_ancestor() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);
    let first = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    fs::write(fixture.repo.join("source.txt"), "second\n").unwrap();
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);

    let published = fixture.forkctl_ok(&["--format", "json", "publish", "--append"]);
    let published: serde_json::Value = serde_json::from_str(&published).unwrap();
    assert_eq!(published["result"]["mode"], "append");
    assert_eq!(published["result"]["fast_forward"], true);
    assert_eq!(
        published["result"]["recovery_tags"]
            .as_array()
            .unwrap()
            .as_slice(),
        <&[serde_json::Value]>::default()
    );
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "HEAD"]),
        stg_top_commit(&fixture.repo)
    );

    let second = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);
    assert_ne!(first, second);
    git_ok(
        &fixture.repo,
        ["merge-base", "--is-ancestor", &first, &second],
    );
    let repeated = fixture.forkctl_ok(&["--format", "json", "publish", "--append"]);
    let repeated: serde_json::Value = serde_json::from_str(&repeated).unwrap();
    assert_eq!(repeated["result"]["already_published"], true);
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "origin/main"]),
        second
    );
}

#[test]
fn publish_append_fresh_clone_hydrates_declared_stack() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);

    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    fs::write(fixture.repo.join("source.txt"), "second\n").unwrap();
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["publish", "--append"]);

    let remote = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "origin"]);
    let clone = fixture.repo.parent().unwrap().join("append-fresh-clone");
    git_ok(
        fixture.repo.parent().unwrap(),
        ["clone", "--quiet", remote.as_str(), clone.to_str().unwrap()],
    );
    git_ok(&clone, ["config", "user.name", "Forkctl Test"]);
    git_ok(&clone, ["config", "user.email", "forkctl@example.com"]);

    let output = support::forkctl_command(&clone)
        .args(["--manifest", "patches/fork.yaml", "init"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        stg_capture(&clone, ["series", "--all", "--no-prefix"])
            .lines()
            .collect::<Vec<_>>(),
        ["source-change", "fork-tooling"]
    );
    assert_eq!(
        git_capture(&clone, ["rev-parse", "HEAD"]),
        stg_top_commit(&clone)
    );
}

#[test]
fn publish_append_allows_followup_patch_refresh() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);

    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    fs::write(fixture.repo.join("source.txt"), "second\n").unwrap();
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["publish", "--append"]);

    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    fs::write(fixture.repo.join("source.txt"), "third\n").unwrap();
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn publish_append_restores_stack_after_remote_rejection() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);

    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    fs::write(fixture.repo.join("source.txt"), "second\n").unwrap();
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    let stack_tip = stg_top_commit(&fixture.repo);
    let remote = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "origin"]);
    let hook = Path::new(&remote).join("hooks/pre-receive");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    make_executable(&hook);
    let remote_before = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    let publish = fixture.forkctl(&["--format", "json", "publish", "--append"]);
    assert!(!publish.status.success());
    let publish: serde_json::Value = serde_json::from_slice(&publish.stdout).unwrap();
    assert_eq!(publish["error"]["code"], "publication_rejected");
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), stack_tip);
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "HEAD"]),
        stg_top_commit(&fixture.repo)
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        remote_before
    );

    let real_git = isolated_command(&fixture.repo, "sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap();
    let wrapper_dir = fixture.repo.parent().unwrap().join("failing-reset-bin");
    fs::create_dir_all(&wrapper_dir).unwrap();
    let wrapper = wrapper_dir.join("git");
    fs::write(
        &wrapper,
        format!(
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "#!/bin/sh\nif [ \"$1\" = reset ] && [ \"$2\" = --soft ]; then\n  echo simulated-append-reset-failure >&2\n  exit 1\nfi\nexec \"{}\" \"$@\"\n",
            real_git.trim()
        ),
    )
    .unwrap();
    make_executable(&wrapper);
    let mut command = support::forkctl_command(&fixture.repo);
    command
        .args([
            "--manifest",
            "patches/fork.yaml",
            "--format",
            "json",
            "publish",
            "--append",
        ])
        .env(
            "PATH",
            format!("{}:{}", wrapper_dir.display(), env::var("PATH").unwrap()),
        );
    let failed_restore = command.output().unwrap();
    assert!(!failed_restore.status.success());
    let failed_restore = String::from_utf8(failed_restore.stdout).unwrap();
    assert!(failed_restore.contains("publication_rejected"));
    assert!(failed_restore.contains("simulated-append-reset-failure"));
    assert!(failed_restore.contains("also failed to restore local stack"));
}

#[test]
fn publish_append_retry_completes_an_already_pushed_operation() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    fixture.forkctl_ok(&["publish"]);
    let previous_remote = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    advance_upstream(&fixture.repo, "upstream v2\n");
    let rebased = fixture.forkctl_ok(&["--format", "json", "rebase", "--onto", "refs/heads/main"]);
    let rebased: serde_json::Value = serde_json::from_str(&rebased).unwrap();
    let recovery_tag = rebased["result"]["recovery_tag"].as_str().unwrap();
    let recovery_ref = format!("refs/tags/{recovery_tag}");
    let stack_tip = stg_top_commit(&fixture.repo);
    let short = &previous_remote[..previous_remote.len().min(12)];
    git_ok_dynamic(
        &fixture.repo,
        &[
            "merge",
            "-s",
            "ours",
            "--no-ff",
            "-m",
            &format!("forkctl: keep published history {short}"),
            &previous_remote,
        ],
    );
    let bridge = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    git_ok_dynamic(
        &fixture.repo,
        &[
            "push",
            "--atomic",
            &format!("--force-with-lease=refs/heads/main:{previous_remote}"),
            "origin",
            &format!("{recovery_ref}:{recovery_ref}"),
            "HEAD:refs/heads/main",
        ],
    );
    git_ok_dynamic(&fixture.repo, &["reset", "--soft", &stack_tip]);

    let retry = fixture.forkctl_ok(&["--format", "json", "publish", "--append"]);
    let retry: serde_json::Value = serde_json::from_str(&retry).unwrap();
    assert_eq!(retry["result"]["already_published"], true);
    assert_eq!(retry["result"]["head"], bridge);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next()
            .unwrap(),
        bridge
    );
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), stack_tip);
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
}

#[test]
fn publish_append_retry_rejects_a_bridge_with_the_wrong_previous_tip() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    fixture.forkctl_ok(&["publish"]);
    let previous_remote = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    advance_upstream(&fixture.repo, "upstream v2\n");
    fixture.forkctl_ok(&["rebase", "--onto", "refs/heads/main"]);
    let stack_tip = stg_top_commit(&fixture.repo);
    let tree = git_capture(&fixture.repo, ["rev-parse", "HEAD^{tree}"]);
    let unrelated_previous = git_capture_dynamic(
        &fixture.repo,
        &[
            "commit-tree",
            &tree,
            "-p",
            &previous_remote,
            "-m",
            "unrelated published history",
        ],
    );
    let short = &previous_remote[..previous_remote.len().min(12)];
    let malformed_bridge = git_capture_dynamic(
        &fixture.repo,
        &[
            "commit-tree",
            &tree,
            "-p",
            &stack_tip,
            "-p",
            &unrelated_previous,
            "-m",
            &format!("forkctl: keep published history {short}"),
        ],
    );
    git_ok_dynamic(
        &fixture.repo,
        &[
            "push",
            &format!("--force-with-lease=refs/heads/main:{previous_remote}"),
            "origin",
            &format!("{malformed_bridge}:refs/heads/main"),
        ],
    );

    let retry = fixture.forkctl(&["--format", "json", "publish", "--append"]);
    assert!(!retry.status.success());
    let retry: serde_json::Value = serde_json::from_slice(&retry.stdout).unwrap();
    assert_eq!(retry["error"]["code"], "remote_advanced");
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), stack_tip);
    assert_operation_present(&fixture);
}

#[test]
fn publish_append_completes_ready_rebase_operation() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    fixture.forkctl_ok(&["publish"]);
    let previous_remote = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    advance_upstream(&fixture.repo, "upstream v2\n");
    fixture.forkctl_ok(&["rebase", "--onto", "refs/heads/main"]);
    let published = fixture.forkctl_ok(&["--format", "json", "publish", "--append"]);
    let published: serde_json::Value = serde_json::from_str(&published).unwrap();
    assert_eq!(published["result"]["mode"], "append");
    assert_eq!(published["result"]["fast_forward"], true);
    assert_eq!(
        published["result"]["recovery_tags"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "HEAD"]),
        stg_top_commit(&fixture.repo)
    );
    let current_remote = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);
    git_ok(
        &fixture.repo,
        [
            "merge-base",
            "--is-ancestor",
            &previous_remote,
            &current_remote,
        ],
    );
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_null());
    fixture.forkctl_ok(&["check"]);
}

const GITHUB_URL: &str = "https://github.com/example/downstream.git";
const GITHUB_REPO: &str = "github.com/example/downstream";
const PROPOSAL_REF: &str = "refs/heads/forkctl/proposal/main";
const PROPOSAL_URL: &str = "https://github.com/example/downstream/pull/1";

/// A recording `gh` on `PATH`. `pr list` prints the open pull request, `pr
/// create` opens one, `pr view` prints the remote proposal's head commit and
/// branch, and a `fail-<verb>` file makes that verb exit non-zero with a
/// GitHub-style error.
const GH_STUB: &str = r#"#!/bin/sh
dir='@DIR@'
{ for arg in "$@"; do printf '%s\n' "$arg"; done; printf '%s\n' '--end--'; } >> "$dir/calls"
verb="$1-$2"
if [ -e "$dir/fail-$verb" ]; then
  echo "HTTP 404: Not Found" >&2
  exit 1
fi
case "$verb" in
  pr-list) if [ -e "$dir/open" ]; then cat "$dir/open"; fi ;;
  pr-create) printf '%s\n' '@URL@' > "$dir/open"; printf '%s\n' '@URL@' ;;
  pr-edit) printf '%s\n' "$3" ;;
  pr-view) printf '%s forkctl/proposal/main\n' "$(git ls-remote origin refs/heads/forkctl/proposal/main | cut -f1)" ;;
  *) echo "unexpected gh $*" >&2; exit 2 ;;
esac
"#;

struct GhStub {
    dir: PathBuf,
}

impl GhStub {
    /// Points `origin` at a GitHub URL that git rewrites to the fixture remote.
    fn install(fixture: &Fixture) -> Self {
        let root = fixture.repo.parent().unwrap();
        let bare = root.join("downstream.git");
        git_ok_dynamic(
            &fixture.repo,
            &[
                "config",
                &format!("url.{}.insteadOf", bare.display()),
                GITHUB_URL,
            ],
        );
        git_ok_dynamic(&fixture.repo, &["remote", "set-url", "origin", GITHUB_URL]);
        let dir = root.join("gh-stub");
        fs::create_dir_all(&dir).unwrap();
        let gh = dir.join("gh");
        fs::write(
            &gh,
            GH_STUB
                .replace("@DIR@", &dir.display().to_string())
                .replace("@URL@", PROPOSAL_URL),
        )
        .unwrap();
        make_executable(&gh);
        Self { dir }
    }

    fn fail(&self, verb: &str) {
        fs::write(self.dir.join(format!("fail-{verb}")), "").unwrap();
    }

    /// Each invocation, its arguments joined by newlines.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .split("--end--\n")
            .filter(|call| !call.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn forkctl(&self, fixture: &Fixture, args: &[&str]) -> Output {
        self.forkctl_with_path(fixture, args, &self.dir)
    }

    fn forkctl_with_path(&self, fixture: &Fixture, args: &[&str], first: &Path) -> Output {
        let mut path = env::split_paths(&env::var_os("PATH").unwrap()).collect::<Vec<_>>();
        path.insert(0, self.dir.clone());
        path.insert(0, first.to_path_buf());
        support::forkctl_command(&fixture.repo)
            .args(["--manifest", "patches/fork.yaml"])
            .args(args)
            .env("PATH", env::join_paths(path).unwrap())
            .output()
            .unwrap()
    }
}

fn json_output(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "{error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn remote_proposal_tip(fixture: &Fixture) -> Option<String> {
    git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", PROPOSAL_REF])
        .split_whitespace()
        .next()
        .map(str::to_string)
}

fn change_source_patch(fixture: &Fixture, contents: &str) {
    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    fs::write(fixture.repo.join("source.txt"), contents).unwrap();
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);
}

/// A published stack with one pending change to `source-change` and a stubbed
/// GitHub origin.
fn proposal_fixture() -> (Fixture, GhStub) {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);
    change_source_patch(&fixture, "proposed\n");
    let stub = GhStub::install(&fixture);
    (fixture, stub)
}

#[test]
fn publish_propose_updates_the_open_proposal_then_promotes() {
    let (fixture, stub) = proposal_fixture();
    let first = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    let proposed = stub.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(
        proposed.status.success(),
        "{}",
        String::from_utf8_lossy(&proposed.stdout)
    );
    let proposed = json_output(&proposed);
    assert_eq!(proposed["result"]["mode"], "propose");
    assert_eq!(
        proposed["result"]["proposal_branch"],
        "forkctl/proposal/main"
    );
    assert_eq!(proposed["result"]["proposal_url"], PROPOSAL_URL);
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "origin/main"]),
        first
    );
    let review = proposed["result"]["head"].as_str().unwrap();
    let review_tree =
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{review}^{{tree}}")]);
    let head_tree = git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD^{tree}"]);
    assert_eq!(review_tree, head_tree);
    assert_eq!(remote_proposal_tip(&fixture).as_deref(), Some(review));

    assert_first_proposal_calls(&stub.calls());

    change_source_patch(&fixture, "proposed again\n");
    let updated = stub.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(
        updated.status.success(),
        "second proposal failed: {}",
        String::from_utf8_lossy(&updated.stdout)
    );
    let updated = json_output(&updated);
    assert_eq!(updated["result"]["proposal_url"], PROPOSAL_URL);
    let update = updated["result"]["head"].as_str().unwrap();
    assert_ne!(update, review);
    assert_eq!(remote_proposal_tip(&fixture).as_deref(), Some(update));
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{update}^")]),
        first
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{update}^{{tree}}")]),
        git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD^{tree}"])
    );
    let calls = stub.calls();
    assert_eq!(calls.len(), 4, "{calls:?}");
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    assert!(calls[2].starts_with("pr\nlist\n"), "{calls:?}");
    assert!(
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        calls[3].starts_with(&format!("pr\nedit\n{PROPOSAL_URL}\n")),
        "{calls:?}"
    );

    let promoted = fixture.forkctl_ok(&["--format", "json", "publish", "--promote"]);
    let promoted: serde_json::Value = serde_json::from_str(&promoted).unwrap();
    assert_eq!(promoted["result"]["mode"], "rewrite");
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "origin/main"]),
        git_capture(&fixture.repo, ["rev-parse", "HEAD"])
    );
}

#[test]
fn publish_promote_takes_the_proposal_pull_request_url() {
    let (fixture, stub) = proposal_fixture();
    let proposed = stub.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(proposed.status.success());
    let review = json_output(&proposed)["result"]["head"]
        .as_str()
        .unwrap()
        .to_string();
    // Only the pull request leads to the proposal: the clone has no ref for it.
    git_ok(&fixture.repo, ["update-ref", "-d", PROPOSAL_REF]);

    let elsewhere = stub.forkctl(
        &fixture,
        &[
            "--format",
            "json",
            "publish",
            "--promote",
            "--proposal",
            "https://github.com/example/other/pull/1",
        ],
    );
    assert!(!elsewhere.status.success());
    assert_eq!(json_output(&elsewhere)["error"]["code"], "invalid_request");

    // GitHub links an owner and repository in any case.
    let promoted = stub.forkctl(
        &fixture,
        &[
            "--format",
            "json",
            "publish",
            "--promote",
            "--proposal",
            "https://github.com/Example/Downstream/pull/1",
        ],
    );
    assert!(
        promoted.status.success(),
        "{}",
        String::from_utf8_lossy(&promoted.stdout)
    );
    assert_eq!(json_output(&promoted)["result"]["mode"], "rewrite");
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "origin/main"]),
        git_capture(&fixture.repo, ["rev-parse", "HEAD"])
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{review}^{{tree}}")]),
        git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD^{tree}"])
    );
    let calls = stub.calls();
    assert!(
        calls
            .last()
            .unwrap()
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            .starts_with(&format!("pr\nview\n1\n--repo\n{GITHUB_REPO}\n")),
        "{calls:?}"
    );
}

fn assert_first_proposal_calls(calls: &[String]) {
    assert_eq!(calls.len(), 2, "{calls:?}");
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    assert!(calls[0].starts_with("pr\nlist\n"), "{calls:?}");
    assert!(
        calls[0].contains("map(select(.isCrossRepository | not))"),
        "{calls:?}"
    );
    let create = &calls[1];
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    assert!(create.starts_with("pr\ncreate\n"), "{create}");
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    assert!(create.contains("\n--draft\n"), "{create}");
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    assert!(create.contains("\nforkctl: propose main at "), "{create}");
    assert!(create.contains("`source-change` (source)"), "{create}");
    assert!(
        create.contains("mise run fork publish --promote"),
        "{create}"
    );
    for call in calls {
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        assert!(call.contains(&format!("--repo\n{GITHUB_REPO}\n")), "{call}");
    }
}

#[test]
fn publish_propose_lease_keeps_a_concurrent_proposal_update() {
    let (fixture, stub) = proposal_fixture();
    let real_git = isolated_command(&fixture.repo, "sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    assert!(real_git.status.success());
    let real_git = String::from_utf8(real_git.stdout).unwrap();
    let root = fixture.repo.parent().unwrap();
    let bare = root.join("downstream.git");
    let wrapper_dir = root.join("racing-push-bin");
    fs::create_dir_all(&wrapper_dir).unwrap();
    let wrapper = wrapper_dir.join("git");
    // Another writer moves the proposal branch after forkctl read it and before
    // its push.
    fs::write(
        &wrapper,
        format!(
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "#!/bin/sh\nreal=\"{}\"\nif [ \"$1\" = push ]; then\n  case \"$*\" in\n    *forkctl/proposal*) \"$real\" --git-dir=\"{}\" update-ref {PROPOSAL_REF} refs/heads/main ;;\n  esac\nfi\nexec \"$real\" \"$@\"\n",
            real_git.trim(),
            bare.display()
        ),
    )
    .unwrap();
    make_executable(&wrapper);

    let raced = stub.forkctl_with_path(
        &fixture,
        &["--format", "json", "publish", "--propose"],
        &wrapper_dir,
    );
    assert!(!raced.status.success());
    let other_writer = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);
    assert_eq!(remote_proposal_tip(&fixture), Some(other_writer));
    // The rejected proposal never reached the local proposal ref that
    // `--promote` reads first.
    assert!(
        git_capture_dynamic(&fixture.repo, &["for-each-ref", PROPOSAL_REF]).is_empty(),
        "a rejected proposal left a local proposal ref"
    );
}

#[test]
fn publish_propose_fails_before_the_push_when_gh_cannot_read_the_repository() {
    let (fixture, stub) = proposal_fixture();
    stub.fail("pr-list");

    let output = stub.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "subprocess_failed");
    assert!(
        output["error"]["message"]
            .as_str()
            .unwrap()
            .contains("HTTP 404: Not Found"),
        "{output}"
    );
    assert_eq!(remote_proposal_tip(&fixture), None);
}

#[test]
fn publish_propose_fails_before_the_push_when_gh_is_missing() {
    let (fixture, _stub) = proposal_fixture();
    let tools = fixture.repo.parent().unwrap().join("no-gh-bin");
    fs::create_dir_all(&tools).unwrap();
    for program in ["git", "stg"] {
        let found = isolated_command(&fixture.repo, "sh")
            .args(["-c", &format!("command -v {program}")])
            .output()
            .unwrap();
        assert!(found.status.success());
        symlink(
            String::from_utf8(found.stdout).unwrap().trim(),
            tools.join(program),
        )
        .unwrap();
    }

    let output = support::forkctl_command(&fixture.repo)
        .args([
            "--manifest",
            "patches/fork.yaml",
            "--format",
            "json",
            "publish",
            "--propose",
        ])
        .env("PATH", &tools)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "subprocess_failed", "{output}");
    assert!(
        output["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("gh could not run"),
        "{output}"
    );
    assert_eq!(remote_proposal_tip(&fixture), None);
}

#[test]
fn publish_propose_reports_a_failed_create_after_the_push() {
    let (fixture, stub) = proposal_fixture();
    stub.fail("pr-create");

    let output = stub.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "subprocess_failed");
    assert_eq!(output["error"]["retryable"], true);
    let message = output["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("proposal branch forkctl/proposal/main was pushed"),
        "{message}"
    );
    assert!(message.contains("HTTP 404: Not Found"), "{message}");
    assert!(remote_proposal_tip(&fixture).is_some());
}

#[test]
fn publish_propose_refuses_a_remote_that_names_no_github_repository() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);
    change_source_patch(&fixture, "proposed\n");

    let output = fixture.forkctl(&["--format", "json", "publish", "--propose"]);
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "invalid_request", "{output}");
    assert_eq!(remote_proposal_tip(&fixture), None);

    let token_url = "https://user:token@gitlab.example.com/group/sub/repo.git";
    let bare = fixture.repo.parent().unwrap().join("downstream.git");
    git_ok_dynamic(
        &fixture.repo,
        &[
            "config",
            &format!("url.{}.insteadOf", bare.display()),
            token_url,
        ],
    );
    git_ok_dynamic(&fixture.repo, &["remote", "set-url", "origin", token_url]);
    let output = fixture.forkctl(&["--format", "json", "publish", "--propose"]);
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "invalid_request", "{output}");
    let message = output["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("https://gitlab.example.com/group/sub/repo.git"),
        "{message}"
    );
    assert!(!output.to_string().contains("token"), "{output}");
}

#[test]
fn publish_propose_dry_run_makes_no_gh_calls() {
    let (fixture, stub) = proposal_fixture();

    let output = stub.forkctl(&fixture, &["publish", "--propose", "-n"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stub.calls().is_empty(), "{:?}", stub.calls());
    assert_eq!(remote_proposal_tip(&fixture), None);
}

#[test]
fn bootstrap_and_rebase_accept_an_off_branch_release_tag() {
    let fixture = Fixture::fresh_upstream_clone();
    let upstream_work = fixture.repo.parent().unwrap().join("upstream-work");
    let branch_tip = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    let first_release = tag_off_branch_release(&upstream_work, "v1.0.0");
    git_ok(
        &fixture.repo,
        ["fetch", "--quiet", "upstream", "tag", "v1.0.0"],
    );
    git_ok(&fixture.repo, ["reset", "--quiet", "--hard", "v1.0.0"]);
    // A clone that never fetched the upstream branch still bootstraps.
    git_ok(
        &fixture.repo,
        ["update-ref", "-d", "refs/remotes/upstream/main"],
    );
    let args = fixture.bootstrap_args();
    let base = args.iter().position(|arg| arg == "--base").unwrap() + 1;
    let mut args = args.iter().map(String::as_str).collect::<Vec<_>>();
    args[base] = "refs/tags/v1.0.0";

    // The release commit is drift below the stack, and nothing is written until
    // it is allowed.
    let refused = fixture.forkctl(&[&["--format", "json"], args.as_slice()].concat());
    assert!(!refused.status.success());
    let refused = json_output(&refused);
    assert_eq!(refused["error"]["code"], "check_failed", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("pre-stack drift is outside scope: VERSION"),
        "{refused}"
    );
    assert!(!fixture.repo.join("patches/fork.yaml").exists());
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        ""
    );

    args.extend(["--allow-base", "VERSION"]);
    fixture.forkctl_ok(&args);
    let check = fixture.forkctl_ok(&["--format", "json", "check"]);
    let check: serde_json::Value = serde_json::from_str(&check).unwrap();
    assert_eq!(check["result"]["canonical_base"], branch_tip, "{check}");
    assert_eq!(check["result"]["stack_base"], first_release, "{check}");

    git_ok(&upstream_work, ["checkout", "--quiet", "main"]);
    fs::write(upstream_work.join("upstream.txt"), "upstream\n").unwrap();
    git_ok(&upstream_work, ["add", "upstream.txt"]);
    git_ok(&upstream_work, ["commit", "--quiet", "-m", "upstream work"]);
    git_ok(&upstream_work, ["push", "--quiet", "origin", "main"]);
    let next_branch_tip = git_capture(&upstream_work, ["rev-parse", "HEAD"]);
    let next_release = tag_off_branch_release(&upstream_work, "v1.1.0");

    fixture.forkctl_ok(&["rebase", "--onto", "refs/tags/v1.1.0"]);
    let check = fixture.forkctl_ok(&["--format", "json", "check"]);
    let check: serde_json::Value = serde_json::from_str(&check).unwrap();
    assert_eq!(
        check["result"]["canonical_base"], next_branch_tip,
        "{check}"
    );
    assert_eq!(check["result"]["stack_base"], next_release, "{check}");
}

#[test]
fn bootstrap_refuses_a_base_without_upstream_history() {
    let fixture = Fixture::fresh_upstream_clone();
    let upstream_work = fixture.repo.parent().unwrap().join("upstream-work");
    git_ok(
        &upstream_work,
        ["checkout", "--quiet", "--orphan", "orphan"],
    );
    git_ok(&upstream_work, ["rm", "--quiet", "-r", "-f", "."]);
    fs::write(upstream_work.join("base.txt"), "base\n").unwrap();
    git_ok(&upstream_work, ["add", "base.txt"]);
    git_ok(
        &upstream_work,
        ["commit", "--quiet", "-m", "unrelated root"],
    );
    git_ok(
        &upstream_work,
        ["tag", "--annotate", "unrelated", "-m", "unrelated"],
    );
    git_ok(&upstream_work, ["push", "--quiet", "origin", "unrelated"]);
    git_ok(
        &fixture.repo,
        ["fetch", "--quiet", "upstream", "tag", "unrelated"],
    );
    git_ok(&fixture.repo, ["reset", "--quiet", "--hard", "unrelated"]);
    let args = fixture.bootstrap_args();
    let base = args.iter().position(|arg| arg == "--base").unwrap() + 1;
    let mut args = args.iter().map(String::as_str).collect::<Vec<_>>();
    args[base] = "refs/tags/unrelated";

    let refused = fixture.forkctl(&[&["--format", "json"], args.as_slice()].concat());
    assert!(!refused.status.success());
    let refused = json_output(&refused);
    assert_eq!(refused["error"]["code"], "invalid_request", "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("shares no history with refs/remotes/upstream/main"),
        "{refused}"
    );
    assert!(!fixture.repo.join("patches/fork.yaml").exists());
}

/// Commits a version bump on a detached head above upstream main and pushes
/// only its tag, the way a release tag sits off the branch it was cut from.
fn tag_off_branch_release(upstream_work: &Path, tag: &str) -> String {
    git_ok(upstream_work, ["checkout", "--quiet", "--detach", "main"]);
    fs::write(upstream_work.join("VERSION"), format!("{tag}\n")).unwrap();
    git_ok(upstream_work, ["add", "VERSION"]);
    git_ok(upstream_work, ["commit", "--quiet", "-m", "release"]);
    git_ok(upstream_work, ["tag", "--annotate", tag, "-m", tag]);
    git_ok(upstream_work, ["push", "--quiet", "origin", tag]);
    git_capture(upstream_work, ["rev-parse", "HEAD"])
}

#[test]
fn bootstrap_from_a_fresh_upstream_clone_needs_no_manual_step() {
    let fixture = Fixture::fresh_upstream_clone();
    let base = git_capture(&fixture.repo, ["rev-parse", "HEAD"]);
    assert_eq!(
        git_capture_dynamic(
            &fixture.repo,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}"
            ]
        ),
        "upstream/main"
    );
    fs::write(
        fixture.repo.join("mise.toml"),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "[tasks.fork]\nrun = \"forkctl\"\n",
    )
    .unwrap();
    fs::write(fixture.repo.join("notes.txt"), "unrelated\n").unwrap();
    // The ledger is inside the bookkeeping scope, but bootstrap writes it, so
    // an existing untracked ledger refuses rather than being overwritten.
    fs::write(fixture.repo.join("PATCHES.md"), "operator notes\n").unwrap();
    // A stray export from an earlier attempt is generated territory too.
    fs::create_dir_all(fixture.repo.join("patches/downstream")).unwrap();
    fs::write(
        fixture.repo.join("patches/downstream/0001-stray.patch"),
        "stale\n",
    )
    .unwrap();
    let args = fixture.bootstrap_args();
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();

    let refused = fixture.forkctl(&[&["--format", "json"], args.as_slice()].concat());
    assert!(!refused.status.success());
    let refused = json_output(&refused);
    assert_eq!(refused["error"]["code"], "dirty_worktree", "{refused}");
    assert_eq!(
        refused["error"]["details"]["paths"],
        serde_json::json!([
            "PATCHES.md",
            "notes.txt",
            "patches/downstream/0001-stray.patch"
        ])
    );
    assert_eq!(
        fs::read_to_string(fixture.repo.join("PATCHES.md")).unwrap(),
        "operator notes\n"
    );
    assert!(!fixture.repo.join("patches/fork.yaml").exists());
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        ""
    );
    fs::remove_file(fixture.repo.join("notes.txt")).unwrap();
    fs::remove_file(fixture.repo.join("PATCHES.md")).unwrap();
    fs::remove_dir_all(fixture.repo.join("patches")).unwrap();

    let plan = fixture.forkctl_ok(&[&["--format", "json"], args.as_slice(), &["-n"]].concat());
    let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
    assert_eq!(
        plan["result"]["ref_updates"],
        serde_json::json!([format!("{base} -> origin refs/heads/main (create)")]),
        "{plan}"
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"]),
        ""
    );

    fixture.forkctl_ok(&args);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", "refs/heads/main"])
            .split_whitespace()
            .next(),
        Some(base.as_str())
    );
    assert_eq!(
        git_capture_dynamic(
            &fixture.repo,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}"
            ]
        ),
        "origin/main"
    );
    git_ok_dynamic(&fixture.repo, &["ls-files", "--error-unmatch", "mise.toml"]);
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["status", "--porcelain"]),
        ""
    );

    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    let published = fixture.forkctl_ok(&["--format", "json", "publish"]);
    let published: serde_json::Value = serde_json::from_str(&published).unwrap();
    assert_eq!(published["result"]["fast_forward"], true, "{published}");
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "origin/main"]),
        git_capture(&fixture.repo, ["rev-parse", "HEAD"])
    );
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

#[test]
fn publish_propose_reports_a_failed_local_ref_update_after_the_push() {
    let (fixture, stub) = proposal_fixture();
    let real_git = isolated_command(&fixture.repo, "sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    assert!(real_git.status.success());
    let wrapper_dir = fixture
        .repo
        .parent()
        .unwrap()
        .join("failing-update-ref-bin");
    fs::create_dir_all(&wrapper_dir).unwrap();
    let wrapper = wrapper_dir.join("git");
    fs::write(
        &wrapper,
        format!(
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "#!/bin/sh\nif [ \"$1\" = update-ref ] && [ \"$2\" = {PROPOSAL_REF} ]; then\n  echo simulated-update-ref-failure >&2\n  exit 1\nfi\nexec \"{}\" \"$@\"\n",
            String::from_utf8(real_git.stdout).unwrap().trim()
        ),
    )
    .unwrap();
    make_executable(&wrapper);

    let output = stub.forkctl_with_path(
        &fixture,
        &["--format", "json", "publish", "--propose"],
        &wrapper_dir,
    );
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["retryable"], true, "{output}");
    let message = output["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("proposal branch forkctl/proposal/main was pushed"),
        "{message}"
    );
    assert!(
        message.contains("simulated-update-ref-failure"),
        "{message}"
    );
    assert!(remote_proposal_tip(&fixture).is_some());
}
