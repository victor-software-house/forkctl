//! Declared checks, commit trailers, replay path changes, renames, and sandbox
//! isolation.

use std::fs;

use indoc::{formatdoc, indoc};
use rstest::rstest;

use crate::common::lifecycle::{commit_remote_file, create_source_patch};
use crate::common::{
    Fixture, capture, git_capture_dynamic, git_ok, isolated_command, read_manifest_json,
    stg_ok_dynamic,
};

const ADA_TRAILER: &str = "Co-authored-by: Ada <ada@example.com>";
const GRACE_TRAILER: &str = "Co-authored-by: Grace <grace@example.com>";
const LINUS_TRAILER: &str = "Co-authored-by: Linus <linus@example.com>";
const CREDITED_MANAGED: &[&str] = &[
    "credited",
    "",
    "Downstream-Reason: Carry upstream code.",
    "Upstream-Status: not-submitted",
    "Drop-When: Upstream merges the code.",
];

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
    fixture.write_file("kept.txt", "downstream only\n");
    fixture.write_file("shared.txt", "shared content\n");
    git_ok(&fixture.repo, ["add", "kept.txt", "shared.txt"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);

    commit_remote_file(
        &fixture.repo,
        "upstream",
        "absorb-upstream",
        "shared.txt",
        "shared content\n",
        "upstream adopts file",
    );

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
    let manifest = read_manifest_json(&fixture.repo.join("patches/fork.yaml"));
    let path_change = &manifest["history"][0]["path_changes"][0];
    assert_eq!(path_change["patch"], "two-file-change");
    assert_eq!(
        path_change["lost_paths"].as_array().unwrap(),
        &vec![serde_json::Value::from("shared.txt")]
    );
    let ledger = fs::read_to_string(fixture.repo.join("PATCHES.md")).unwrap();
    let expected_row = format!(
        "| replay path change | `two-file-change` | `{}` | `refs/heads/main` (`{}`) | Lost paths after replay: shared.txt |",
        path_change["commit"].as_str().unwrap(),
        manifest["history"][0]["target"]["commit"].as_str().unwrap(),
    );
    if !ledger.lines().any(|line| line == expected_row) {
        let message = formatdoc! {"
            ledger lacks replay path-change row {expected_row}:
            {ledger}
        "};
        panic!("{message}");
    }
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
    fixture.copy_fixture(
        "rules/unguarded-spawn.yml",
        "fork-rules/unguarded-spawn.yml",
    );
    fixture.write_file(
        "crates/terminal/src/guard.rs",
        indoc! {"
            pub fn spawn_terminal_guarded(cmd: &str) -> u32 {
                spawn_terminal(cmd)
            }

            fn spawn_terminal(cmd: &str) -> u32 {
                cmd.len() as u32
            }
        "},
    );
    git_ok(&fixture.repo, ["add", "crates", "fork-rules"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    let check = fixture.forkctl_ok(&["--format", "json", "check"]);
    let check: serde_json::Value = serde_json::from_str(&check).unwrap();
    assert_eq!(check["result"]["declared_checks"], 1);

    // Upstream later adds a caller in a crate the patch does not own and that
    // did not exist when the patch was written. The declared check must
    // still notice.
    commit_remote_file(
        &fixture.repo,
        "upstream",
        "upstream-new-case",
        "crates/panes/src/split.rs",
        indoc! {r#"
            pub fn open_split() -> u32 {
                spawn_terminal("zsh")
            }
        "#},
        "upstream adds a caller",
    );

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
        r#"owned-only=test "$(echo {files})" = owned/kept.txt"#,
        "--check",
        r#"wider=test "$(echo {files} | wc -w)" -eq 2"#,
        "--check-glob",
        "wider=**/*.txt",
    ]);
    fixture.write_file("owned/kept.txt", "downstream\n");
    git_ok(&fixture.repo, ["add", "owned"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    let check = fixture.forkctl_ok(&["--format", "json", "check"]);
    let check: serde_json::Value = serde_json::from_str(&check).unwrap();
    assert_eq!(check["result"]["declared_checks"], 2);
    let ledger = fs::read_to_string(fixture.repo.join("PATCHES.md")).unwrap();
    if !ledger.contains("| `scoped-default` | `owned-only` | stack | `owned/**` |") {
        let message = formatdoc! {"
            ledger lacks the default-scope check row:
            {ledger}
        "};
        panic!("{message}");
    }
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
    fixture.write_file("owned.txt", "downstream\n");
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
    fixture.write_file("lower.txt", "lower\n");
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

fn credited_trailer_fixture() -> Fixture {
    let fixture = Fixture::new();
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
    fixture.write_file("credited.txt", "downstream\n");
    git_ok(&fixture.repo, ["add", "credited.txt"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    fixture.forkctl_ok(&["check"]);
    fixture
}

#[test]
fn check_verifies_declared_trailers() {
    let fixture = credited_trailer_fixture();

    let commit = capture(&fixture.repo, "stg", &["id", "credited"]);
    let message = git_capture_dynamic(&fixture.repo, &["log", "-1", "--format=%B", &commit]);
    assert_eq!(
        message.lines().collect::<Vec<_>>(),
        [CREDITED_MANAGED, &[ADA_TRAILER, GRACE_TRAILER]].concat()
    );
    let ledger = fs::read_to_string(fixture.repo.join("PATCHES.md")).unwrap();
    if !ledger.contains("| `credited` | `Co-authored-by` | `Grace <grace@example.com>` |") {
        let message = formatdoc! {"
            ledger lacks the trailer row:
            {ledger}
        "};
        panic!("{message}");
    }
    let show = fixture.forkctl_ok(&["--format", "json", "patch", "show", "credited"]);
    let show: serde_json::Value = serde_json::from_str(&show).unwrap();
    assert_eq!(
        show["result"]["patch"]["trailers"][1]["value"],
        "Grace <grace@example.com>"
    );

    let signed = [
        CREDITED_MANAGED,
        &[
            ADA_TRAILER,
            GRACE_TRAILER,
            "Signed-off-by: Ada <ada@example.com>",
        ],
    ]
    .concat()
    .join("\n");
    stg_ok_dynamic(&fixture.repo, &["edit", "credited", "--message", &signed]);
    fixture.forkctl_ok(&["check"]);
}

#[rstest]
#[case::missing(&[ADA_TRAILER])]
#[case::extra(&[ADA_TRAILER, GRACE_TRAILER, LINUS_TRAILER])]
fn check_rejects_mismatched_declared_trailers(#[case] trailers: &[&str]) {
    let fixture = credited_trailer_fixture();
    let rewritten = [CREDITED_MANAGED, trailers].concat().join("\n");
    stg_ok_dynamic(
        &fixture.repo,
        &["edit", "credited", "--message", &rewritten],
    );
    let failed = fixture.forkctl(&["--format", "json", "check"]);
    assert!(
        !failed.status.success(),
        "mismatched co-author passed check"
    );
    let failed: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failed["error"]["code"], "check_failed", "{failed}");
    let reason = failed["error"]["message"].as_str().unwrap();
    assert!(reason.contains("trailer Co-authored-by"), "{reason}");
    stg_ok_dynamic(&fixture.repo, &["undo"]);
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
    read_manifest_json(&fixture.repo.join("patches/fork.yaml"))["patches"][0]["trailers"].clone()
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
    .map(str::to_owned)
    .collect()
}

#[test]
fn fixture_processes_use_private_home_git_config_and_templates() {
    let fixture = Fixture::new();
    let sandbox = fixture.repo.parent().unwrap().join(".forkctl-test-env");

    let environment = isolated_command(&fixture.repo, "sh")
        .args([
            "-c",
            r#"printf '%s\n%s\n%s\n%s\n' "$HOME" "$XDG_CONFIG_HOME" "$LC_ALL" "$TZ""#,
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

    let global = isolated_command(&fixture.repo, "git")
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
