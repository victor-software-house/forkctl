//! Integration tests for native GitHub REST and Smart HTTP bootstrap `init`
//! paths (branch creation, default-branch updates, `--no-set-default-branch`,
//! plan-mode zero-network behavior, and missing-token guidance).

#[expect(
    dead_code,
    reason = "shared support modules define helpers used by other integration test binaries"
)]
#[path = "support/github_mock.rs"]
mod github_mock;
#[expect(
    dead_code,
    reason = "shared support fixture defines helpers used by other integration test binaries"
)]
mod support;

use std::path::Path;
use std::process::Output;

use support::{Fixture, forkctl_command, git_ok, isolated_command};

const GITHUB_URL: &str = "https://github.com/example/downstream.git";

fn git_capture(repo: &Path, args: &[&str]) -> String {
    let out = isolated_command(repo, "git")
        .args(args)
        .output()
        .expect("git capture");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn setup_github_remote(fixture: &Fixture) -> github_mock::MockGitHub {
    let root = fixture.repo.parent().unwrap();
    let bare = root.join("downstream.git");
    let instead_of = format!("url.{}.insteadOf", bare.display());
    git_ok(&fixture.repo, ["config", &instead_of, GITHUB_URL]);
    git_ok(&fixture.repo, ["remote", "set-url", "origin", GITHUB_URL]);
    github_mock::MockGitHub::start(bare)
}

fn run_forkctl(
    fixture: &Fixture,
    server: &github_mock::MockGitHub,
    token: Option<&str>,
    args: &[&str],
) -> Output {
    let mut cmd = forkctl_command(&fixture.repo);
    cmd.args(["--manifest", "patches/fork.yaml"])
        .args(args)
        .env("GITHUB_API_URL", server.base_url())
        .env("GITHUB_SERVER_URL", server.base_url());
    if let Some(tok) = token {
        cmd.env("GITHUB_TOKEN", tok);
    }
    cmd.output().unwrap()
}

#[test]
fn bootstrap_init_on_github_uses_rest_when_base_exists_and_updates_default_branch() {
    let fixture = Fixture::fresh_upstream_clone();
    let base_sha = git_capture(&fixture.repo, &["rev-parse", "HEAD"]);
    git_ok(
        &fixture.repo,
        ["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git_ok(&fixture.repo, ["checkout", "--quiet", "-b", "downstream"]);
    let server = setup_github_remote(&fixture);

    let mut args = fixture.bootstrap_args();
    let idx = args
        .iter()
        .position(|a| a == "--downstream-branch")
        .unwrap()
        + 1;
    args[idx] = "downstream".to_owned();
    let str_args: Vec<&str> = args.iter().map(String::as_str).collect();

    let plan_args = [&["--format", "json"], str_args.as_slice(), &["-n"]].concat();
    let plan = run_forkctl(&fixture, &server, Some("ghp_boot_test"), &plan_args);
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stdout)
    );
    assert!(server.calls().is_empty(), "{:?}", server.calls());

    let exec_args = [&["--format", "json"], str_args.as_slice()].concat();
    let output = run_forkctl(&fixture, &server, Some("ghp_boot_test"), &exec_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let calls = server.calls();
    assert!(
        calls.iter().any(|c| c.method == "GET"
            && c.path == format!("/repos/example/downstream/git/commits/{base_sha}")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|c| c.method == "POST" && c.path == "/repos/example/downstream/git/refs"),
        "{calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|c| c.method == "POST" && c.path.ends_with("/git-receive-pack")),
        "existing commit must use REST git/refs, not Smart HTTP push: {calls:?}"
    );
    assert_eq!(server.default_branch().as_deref(), Some("downstream"));
}

#[test]
fn bootstrap_init_on_github_pushes_missing_base_via_smart_http_and_honors_no_set_default_branch() {
    let fixture = Fixture::fresh_upstream_clone();
    git_ok(&fixture.repo, ["checkout", "--quiet", "-b", "downstream"]);
    let server = setup_github_remote(&fixture);

    let mut args = fixture.bootstrap_args();
    let idx = args
        .iter()
        .position(|a| a == "--downstream-branch")
        .unwrap()
        + 1;
    args[idx] = "downstream".to_owned();
    args.push("--no-set-default-branch".to_owned());
    let str_args: Vec<&str> = args.iter().map(String::as_str).collect();

    let exec_args = [&["--format", "json"], str_args.as_slice()].concat();
    let output = run_forkctl(&fixture, &server, Some("ghp_boot_test"), &exec_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let calls = server.calls();
    assert!(
        calls
            .iter()
            .any(|c| c.method == "POST" && c.path == "/example/downstream.git/git-receive-pack"),
        "missing base commit must push over Smart HTTP: {calls:?}"
    );
    assert_eq!(server.default_branch(), None);
}

#[test]
fn bootstrap_init_on_github_reports_token_creation_url_when_unauthenticated() {
    let fixture = Fixture::fresh_upstream_clone();
    git_ok(&fixture.repo, ["checkout", "--quiet", "-b", "downstream"]);
    let server = setup_github_remote(&fixture);

    let mut args = fixture.bootstrap_args();
    let idx = args
        .iter()
        .position(|a| a == "--downstream-branch")
        .unwrap()
        + 1;
    args[idx] = "downstream".to_owned();
    let str_args: Vec<&str> = args.iter().map(String::as_str).collect();
    let exec_args = [&["--format", "json"], str_args.as_slice()].concat();

    let output = run_forkctl(&fixture, &server, None, &exec_args);
    assert!(!output.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["error"]["code"], "github_auth_missing", "{parsed}");
    assert_eq!(parsed["error"]["retryable"], false);
    assert!(
        parsed["error"]["message"].as_str().unwrap_or("").contains(
            "https://github.com/settings/tokens/new?scopes=repo,workflow&description=forkctl"
        ),
        "{parsed}"
    );
    assert!(server.calls().is_empty(), "{:?}", server.calls());
}
