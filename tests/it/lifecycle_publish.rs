//! Rewrite publication: atomic leases, recovery tags, retries, and pre-push
//! streaming.

use indoc::indoc;

use crate::common::lifecycle::{
    add_manifest_comment, advance_downstream, advance_upstream, assert_manifest_comment,
    assert_operation_present, create_source_patch,
};
use crate::common::{
    Fixture, assert_success, forkctl_command, git_capture, git_capture_dynamic, git_ok,
    git_ok_dynamic,
};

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
    let output = forkctl_command(&clone)
        .args(["--manifest", "patches/fork.yaml", "init"])
        .output()
        .unwrap();
    assert_success("fresh clone init", &output);
    assert_ne!(
        git_capture_dynamic(&clone, &["tag", "--list", recovery]),
        ""
    );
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
            .to_owned();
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
    assert!(!fixture.git_private_path("forkctl/manifest.json").exists());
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
            .to_owned();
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
    fixture.install_remote_hook(
        "origin",
        "pre-receive",
        indoc! {"
            #!/bin/sh
            echo 'protected branch policy' >&2
            exit 1
        "},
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
    fixture.install_hook(
        "pre-push",
        indoc! {"
            #!/bin/sh
            echo FORKCTL_HOOK_STREAM
        "},
    );

    let pretty = fixture.forkctl(&["--format", "pretty", "publish"]);
    assert_success("pretty publish", &pretty);
    let pretty_stderr = String::from_utf8_lossy(&pretty.stderr);
    assert!(
        pretty_stderr
            .lines()
            .any(|line| line == "FORKCTL_HOOK_STREAM"),
        "pretty publish must stream hook output to stderr: {pretty_stderr}"
    );

    create_source_patch(&fixture, "source-change", "source.txt", "downstream\n");
    let json = fixture.forkctl(&["--format", "json", "publish"]);
    assert_success("json publish", &json);
    assert!(
        json.stderr.is_empty(),
        "json publish must keep stderr empty, got: {}",
        String::from_utf8_lossy(&json.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["status"], "success");
    assert_eq!(parsed["command"], "publish");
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
        .to_owned();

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
