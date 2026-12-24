//! Append publication: bridge merges, hydration, retries, and rejection
//! restoration.

use std::env;

use indoc::indoc;

use crate::common::lifecycle::{
    advance_downstream, advance_upstream, assert_operation_present, change_source_patch,
    create_source_patch,
};
use crate::common::{
    Fixture, assert_success, forkctl_command, git_capture, git_capture_dynamic, git_ok,
    git_ok_dynamic, json_output, stg_capture, stg_top_commit,
};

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

    change_source_patch(&fixture, "second\n");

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

    change_source_patch(&fixture, "second\n");
    fixture.forkctl_ok(&["publish", "--append"]);

    let remote = git_capture_dynamic(&fixture.repo, &["remote", "get-url", "origin"]);
    let clone = fixture.repo.parent().unwrap().join("append-fresh-clone");
    git_ok(
        fixture.repo.parent().unwrap(),
        ["clone", "--quiet", remote.as_str(), clone.to_str().unwrap()],
    );
    git_ok(&clone, ["config", "user.name", "Forkctl Test"]);
    git_ok(&clone, ["config", "user.email", "forkctl@example.com"]);

    let output = forkctl_command(&clone)
        .args(["--manifest", "patches/fork.yaml", "init"])
        .output()
        .unwrap();
    assert_success("append fresh clone init", &output);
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

    change_source_patch(&fixture, "second\n");
    fixture.forkctl_ok(&["publish", "--append"]);

    change_source_patch(&fixture, "third\n");
    fixture.forkctl_ok(&["check"]);
}

#[test]
fn publish_append_restores_stack_after_remote_rejection() {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);

    change_source_patch(&fixture, "second\n");
    let stack_tip = stg_top_commit(&fixture.repo);
    fixture.install_remote_hook(
        "origin",
        "pre-receive",
        indoc! {"
            #!/bin/sh
            exit 1
        "},
    );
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

    let wrapper_dir = fixture.write_git_wrapper(
        "failing-reset-bin",
        indoc! {r#"
            if [ "$1" = reset ] && [ "$2" = --soft ]; then
              echo simulated-append-reset-failure >&2
              exit 1
            fi
        "#}
        .trim_end(),
    );
    let mut command = forkctl_command(&fixture.repo);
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
    let failed_restore = json_output(&failed_restore);
    assert_eq!(
        failed_restore["error"]["code"], "publication_rejected",
        "{failed_restore}"
    );
    assert_eq!(failed_restore["error"]["retryable"], false);
    insta::with_settings!({
        filters => vec![(r"[0-9a-f]{40}", "<sha>")],
        omit_expression => true,
    }, {
        insta::assert_snapshot!(
            "publish_append_restores_stack_after_remote_rejection_message",
            failed_restore["error"]["message"].as_str().unwrap()
        );
    });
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
    const HEAD_TREE: &str = "HEAD^{tree}";
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    fixture.forkctl_ok(&["publish"]);
    let previous_remote = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    advance_upstream(&fixture.repo, "upstream v2\n");
    fixture.forkctl_ok(&["rebase", "--onto", "refs/heads/main"]);
    let stack_tip = stg_top_commit(&fixture.repo);
    let tree = git_capture(&fixture.repo, ["rev-parse", HEAD_TREE]);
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
