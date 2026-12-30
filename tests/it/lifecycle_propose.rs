//! Proposal publication, GitHub pull requests, release tags, and fresh-clone
//! bootstrap.

use std::fs;

use indoc::{formatdoc, indoc};
use insta::assert_snapshot;

use crate::common::{
    Fixture, git_capture, git_capture_dynamic, git_ok, git_ok_dynamic,
    github_mock::RecordedCall,
    json_output,
    lifecycle::{
        PROPOSAL_REF, PROPOSAL_URL, advance_upstream, change_source_patch, create_source_patch,
        install_reject_non_fast_forward_hook, proposal_fixture, remote_proposal_tip,
        tag_off_branch_release, write_repo_file,
    },
    sha_snapshot_settings, snapshot_settings, stg_top_commit,
};

#[test]
fn publish_propose_updates_the_open_proposal_then_promotes() {
    let (fixture, harness) = proposal_fixture();
    let first = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    let proposed = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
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

    assert_first_proposal_calls(&harness.calls());

    change_source_patch(&fixture, "proposed again\n");
    let updated = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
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
    let calls = harness.calls();
    assert!(
        calls
            .iter()
            .any(|c| c.method == "PATCH" && c.path == "/repos/example/downstream/pulls/1"),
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
fn publish_promote_honors_manifest_append_mode_without_force_push() {
    let (fixture, harness) = proposal_fixture();
    fixture.forkctl_ok(&["contract", "edit", "--publish-mode", "append"]);
    fixture.forkctl_ok(&["publish", "--append"]);
    let first = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    // Modify the patch so the stack diverges from `origin/main` (a rewrite
    // would require a force-push).
    change_source_patch(&fixture, "promoted via append\n");

    // Reject non-fast-forward updates on the downstream branch to mirror
    // GitHub's non-force-push branch protection (GH013).
    install_reject_non_fast_forward_hook(&fixture);

    let proposed = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(
        proposed.status.success(),
        "propose failed: {}",
        String::from_utf8_lossy(&proposed.stdout)
    );
    let review = json_output(&proposed)["result"]["head"]
        .as_str()
        .unwrap()
        .to_owned();

    let planned = fixture.forkctl_ok(&["--format", "json", "publish", "--promote", "-n"]);
    let planned: serde_json::Value = serde_json::from_str(&planned).unwrap();
    assert_eq!(planned["mode"], "plan");
    let updates = planned["result"]["ref_updates"].as_array().unwrap();
    assert!(
        !updates
            .iter()
            .any(|u| u.as_str().is_some_and(|s| s.contains("recovery tag"))),
        "append promote plan must not create overwrite recovery tags: {planned}"
    );

    let promoted = fixture.forkctl_ok(&["--format", "json", "publish", "--promote"]);
    let promoted: serde_json::Value = serde_json::from_str(&promoted).unwrap();
    assert_eq!(promoted["result"]["mode"], "append");
    assert_eq!(promoted["result"]["fast_forward"], true);
    assert_eq!(
        promoted["result"]["recovery_tags"]
            .as_array()
            .unwrap()
            .as_slice(),
        <&[serde_json::Value]>::default()
    );

    let second = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);
    assert_ne!(first, second);
    git_ok(
        &fixture.repo,
        ["merge-base", "--is-ancestor", &first, &second],
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{second}^{{tree}}")]),
        git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD^{tree}"])
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{review}^{{tree}}")]),
        git_capture_dynamic(&fixture.repo, &["rev-parse", "HEAD^{tree}"])
    );
    assert_eq!(
        git_capture(&fixture.repo, ["rev-parse", "HEAD"]),
        stg_top_commit(&fixture.repo)
    );
}

#[test]
fn publish_promote_normalizes_append_bridge_and_checks_remote_fallback() {
    let (fixture, harness) = proposal_fixture();
    fixture.forkctl_ok(&["contract", "edit", "--publish-mode", "append"]);
    fixture.forkctl_ok(&["publish", "--append"]);
    let first = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);

    advance_upstream(&fixture.repo, "upstream v2\n");
    fixture.forkctl_ok(&["rebase", "--onto", "refs/heads/main"]);
    let stack_tip = stg_top_commit(&fixture.repo);

    install_reject_non_fast_forward_hook(&fixture);

    let proposed = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(
        proposed.status.success(),
        "propose failed: {}",
        String::from_utf8_lossy(&proposed.stdout)
    );
    let review = json_output(&proposed)["result"]["head"]
        .as_str()
        .unwrap()
        .to_owned();

    // Remove the local proposal branch so promote resolves through the
    // remote-tracking ref instead.
    git_ok(&fixture.repo, ["update-ref", "-d", PROPOSAL_REF]);
    git_ok(
        &fixture.repo,
        [
            "fetch",
            "--quiet",
            "origin",
            "+refs/heads/forkctl/proposal/main:refs/remotes/origin/forkctl/proposal/main",
        ],
    );

    let mismatch = fixture.forkctl(&[
        "--format",
        "json",
        "publish",
        "--promote",
        "--proposal",
        "origin/main",
    ]);
    assert!(!mismatch.status.success());
    assert!(
        json_output(&mismatch)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("does not match HEAD")
    );

    // Leave HEAD on an interrupted append bridge commit above the pending
    // rebase operation's stack tip; promote must normalize before preflight.
    let short = &first[..first.len().min(12)];
    git_ok_dynamic(
        &fixture.repo,
        &[
            "merge",
            "-s",
            "ours",
            "--no-ff",
            "-m",
            &format!("forkctl: keep published history {short}"),
            &first,
        ],
    );
    assert_ne!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), stack_tip);

    let promoted = fixture.forkctl_ok(&["--format", "json", "publish", "--promote"]);
    let promoted: serde_json::Value = serde_json::from_str(&promoted).unwrap();
    assert_eq!(promoted["result"]["mode"], "append");
    assert_eq!(promoted["result"]["fast_forward"], true);
    assert_eq!(git_capture(&fixture.repo, ["rev-parse", "HEAD"]), stack_tip);

    let second = git_capture(&fixture.repo, ["rev-parse", "origin/main"]);
    assert_ne!(first, second);
    git_ok(
        &fixture.repo,
        ["merge-base", "--is-ancestor", &first, &second],
    );
    assert_eq!(
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{second}^{{tree}}")]),
        git_capture_dynamic(&fixture.repo, &["rev-parse", &format!("{review}^{{tree}}")])
    );

    // Re-promoting the old proposal whose parent is `first` now fails because
    // `origin/main` advanced to `second`.
    let stale = fixture.forkctl(&["--format", "json", "publish", "--promote"]);
    assert!(!stale.status.success());
    assert_eq!(json_output(&stale)["error"]["code"], "remote_advanced");
}

#[test]
fn publish_promote_takes_the_proposal_pull_request_url() {
    let (fixture, harness) = proposal_fixture();
    let proposed = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(proposed.status.success());
    let review = json_output(&proposed)["result"]["head"]
        .as_str()
        .unwrap()
        .to_owned();
    // Only the pull request leads to the proposal: the clone has no ref for it.
    git_ok(&fixture.repo, ["update-ref", "-d", PROPOSAL_REF]);

    let elsewhere = harness.forkctl(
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
    let promoted = harness.forkctl(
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
    let calls = harness.calls();
    assert!(
        calls
            .iter()
            .any(|c| c.method == "GET" && c.path == "/repos/example/downstream/pulls/1"),
        "{calls:?}"
    );
}

fn assert_first_proposal_calls(calls: &[RecordedCall]) {
    assert!(
        calls
            .iter()
            .any(|c| c.method == "GET" && c.path.starts_with("/repos/example/downstream/pulls?")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|c| c.method == "POST" && c.path == "/example/downstream.git/git-receive-pack"),
        "{calls:?}"
    );
    let create = calls
        .iter()
        .find(|c| c.method == "POST" && c.path == "/repos/example/downstream/pulls")
        .expect("POST /pulls recorded");
    assert_eq!(create.body["draft"], serde_json::json!(true));
    assert!(
        create.body["title"]
            .as_str()
            .unwrap_or("")
            .starts_with("forkctl: propose main at "),
        "{create:?}"
    );
    let body_text = create.body["body"].as_str().unwrap_or("");
    assert!(
        body_text.contains("`source-change` (source)"),
        "{body_text}"
    );
    assert!(
        body_text.contains("mise run fork publish --promote"),
        "{body_text}"
    );
}

#[test]
fn publish_propose_lease_keeps_a_concurrent_proposal_update() {
    let (fixture, harness) = proposal_fixture();
    // Another writer creates the proposal branch after forkctl inspected refs
    // and right before Smart HTTP receive-pack runs.
    harness
        .server
        .race_ref_before_push(PROPOSAL_REF, "refs/heads/main");

    let raced = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(!raced.status.success());
    let raced_json = json_output(&raced);
    assert_eq!(
        raced_json["error"]["code"], "remote_advanced",
        "{raced_json}"
    );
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
fn publish_propose_fails_before_the_push_when_github_cannot_read_the_repository() {
    let (fixture, harness) = proposal_fixture();
    harness.fail("pulls_list");

    let output = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "github_api_failed", "{output}");
    assert!(
        output["error"]["message"]
            .as_str()
            .unwrap()
            .contains("HTTP 404"),
        "{output}"
    );
    assert_eq!(remote_proposal_tip(&fixture), None);
}

#[test]
fn publish_propose_succeeds_without_gh_on_path() {
    let (fixture, harness) = proposal_fixture();
    let tools = fixture.create_tool_bin("no-gh-bin", &["git", "stg"]);

    let output = harness.forkctl_with_only_path(
        &fixture,
        &["--format", "json", "publish", "--propose"],
        &tools,
    );
    assert!(
        output.status.success(),
        "publish --propose must not require gh: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let parsed = json_output(&output);
    assert_eq!(parsed["result"]["proposal_url"], PROPOSAL_URL);
}

#[test]
fn publish_propose_reports_a_failed_create_after_the_push() {
    let (fixture, harness) = proposal_fixture();
    harness.fail("pulls_create");

    let output = harness.forkctl(&fixture, &["--format", "json", "publish", "--propose"]);
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["code"], "github_api_failed", "{output}");
    assert_eq!(output["error"]["retryable"], true);
    snapshot_settings([(r"127\.0\.0\.1:\d+", "127.0.0.1:<port>")]).bind(|| {
        assert_snapshot!(
            "publish_propose_failed_create_after_push",
            output["error"]["message"].as_str().unwrap()
        );
    });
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
    assert_eq!(
        output["error"]["message"],
        "downstream remote origin URL https://gitlab.example.com/group/sub/repo.git names no GitHub repository; publish --propose opens its pull request there"
    );
    assert!(!output.to_string().contains("token"), "{output}");
}

#[test]
fn publish_propose_dry_run_makes_no_github_calls() {
    let (fixture, harness) = proposal_fixture();

    let output = harness.forkctl(&fixture, &["publish", "--propose", "-n"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(harness.calls().is_empty(), "{:?}", harness.calls());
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
    write_repo_file(&upstream_work, "upstream.txt", "upstream\n");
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
    write_repo_file(&upstream_work, "base.txt", "base\n");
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
    fixture.write_file(
        "mise.toml",
        indoc! {r#"
            [tasks.fork]
            run = "forkctl"
        "#},
    );
    fixture.write_file("notes.txt", "unrelated\n");
    // The ledger is inside the bookkeeping scope, but bootstrap writes it, so
    // an existing untracked ledger refuses rather than being overwritten.
    fixture.write_file("PATCHES.md", "operator notes\n");
    // A stray export from an earlier attempt is generated territory too.
    fixture.write_file("patches/downstream/0001-stray.patch", "stale\n");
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
fn publish_propose_reports_a_failed_local_ref_update_after_the_push() {
    let (fixture, stub) = proposal_fixture();
    let guard = formatdoc! {r#"
        if [ "$1" = update-ref ] && [ "$2" = {PROPOSAL_REF} ]; then
          echo simulated-update-ref-failure >&2
          exit 1
        fi
    "#};
    let wrapper_dir = fixture.write_git_wrapper("failing-update-ref-bin", guard.trim_end());

    let output = stub.forkctl_with_path(
        &fixture,
        &["--format", "json", "publish", "--propose"],
        &wrapper_dir,
    );
    assert!(!output.status.success());
    let output = json_output(&output);
    assert_eq!(output["error"]["retryable"], true, "{output}");
    sha_snapshot_settings().bind(|| {
        assert_snapshot!(
            "publish_propose_failed_local_ref_update_after_push",
            output["error"]["message"].as_str().unwrap()
        );
    });
    assert!(remote_proposal_tip(&fixture).is_some());
}
