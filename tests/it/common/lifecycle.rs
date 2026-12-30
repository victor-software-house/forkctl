use std::{
    env,
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt as _,
    path::Path,
    process::Output,
};

use indoc::{formatdoc, indoc};

use super::{
    Fixture, capture, forkctl_command, git_capture, git_capture_dynamic, git_ok, git_ok_dynamic,
    github_mock::{MockGitHub, RecordedCall},
    isolated_command,
};

pub(crate) const MANIFEST_COMMENT: &str = "# owned by the platform team";
pub(crate) const GITHUB_URL: &str = "https://github.com/example/downstream.git";
pub(crate) const PROPOSAL_REF: &str = "refs/heads/forkctl/proposal/main";
pub(crate) const PROPOSAL_URL: &str = "https://github.com/example/downstream/pull/1";

pub(crate) fn write_repo_file(repo: &Path, relative: &str, contents: &str) {
    let path = repo.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, contents).unwrap();
}

pub(crate) fn add_manifest_comment(fixture: &Fixture) {
    let path = fixture.repo.join("patches/fork.yaml");
    let manifest = fs::read_to_string(&path).unwrap();
    let needle = indoc! {"

        downstream:
    "};
    assert!(manifest.contains(needle), "{manifest}");
    let commented = formatdoc! {"

        {MANIFEST_COMMENT}
        downstream:
    "};
    fs::write(&path, manifest.replacen(needle, &commented, 1)).unwrap();
    fixture.forkctl_ok(&["patch", "select", "fork-tooling"]);
    git_ok(&fixture.repo, ["add", "patches/fork.yaml"]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
    assert_manifest_comment(fixture);
}

pub(crate) fn assert_manifest_comment(fixture: &Fixture) {
    let manifest = fs::read_to_string(fixture.repo.join("patches/fork.yaml")).unwrap();
    let expected = formatdoc! {"
        {MANIFEST_COMMENT}
        downstream:
    "};
    assert!(manifest.contains(&expected), "{manifest}");
}

/// `text` as forkctl 0.0.48 wrote it: schema 1, and `kind` where schema 2
/// says `layer`, `type`, or `event`.
fn schema_1_text(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line == "schema: 2" {
                return "schema: 1".to_owned();
            }
            let body = line.trim_start_matches(' ').trim_start_matches("- ");
            let prefix = &line[..line.len() - body.len()];
            for key in ["layer: ", "type: ", "event: "] {
                if let Some(value) = body.strip_prefix(key) {
                    return format!("{prefix}kind: {value}");
                }
            }
            line.to_owned()
        })
        .flat_map(|line| [line, "\n".to_owned()])
        .collect()
}

/// Rewrites the manifest and ledger in `fixture` into forkctl 0.0.48's schema 1
/// form and refreshes the bookkeeping patch, returning `(current_manifest,
/// current_ledger, schema_1_manifest)`.
pub(crate) fn write_schema_1_bookkeeping(fixture: &Fixture) -> (String, String, String) {
    let manifest_path = fixture.repo.join("patches/fork.yaml");
    let ledger_path = fixture.repo.join("PATCHES.md");
    let current = fs::read_to_string(&manifest_path).unwrap();
    let ledger = fs::read_to_string(&ledger_path).unwrap();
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
    (current, ledger, earlier)
}

/// Starts a source patch that owns `source.txt` and a tracked `tool.lock`,
/// stages both, and installs a pre-commit hook that rewrites `tool.lock`, as
/// `mise` rewrites `mise.lock` after a pin changes.
pub(crate) fn stage_tracked_lockfile_patch(fixture: &Fixture) {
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
    fixture.write_file("source.txt", "downstream\n");
    fixture.write_file("tool.lock", "old\n");
    git_ok(&fixture.repo, ["add", "source.txt", "tool.lock"]);
    install_lockfile_hook(fixture);
}

/// A pre-commit hook that writes `tool.lock`, as a hook that regenerates a
/// lockfile does.
pub(crate) fn install_lockfile_hook(fixture: &Fixture) {
    fixture.install_hook(
        "pre-commit",
        indoc! {r"
            #!/bin/sh
            printf 'locked\n' > tool.lock
        "},
    );
}

/// Commits an export no patch produces into the bookkeeping patch, so the
/// stack fails `check` the way it does when an older forkctl wrote its
/// generated documents.
pub(crate) fn commit_stale_export(fixture: &Fixture) {
    fixture.write_file(
        "patches/downstream/9999-stale.patch",
        "stale generated evidence\n",
    );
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

pub(crate) fn assert_operation_present(fixture: &Fixture) {
    let status = fixture.forkctl_ok(&["--format", "json", "operation", "status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert!(status["result"]["operation"].is_object());
}

pub(crate) fn create_source_patch(fixture: &Fixture, name: &str, path: &str, contents: &str) {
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
    fixture.write_file(path, contents);
    git_ok(&fixture.repo, ["add", path]);
    fixture.forkctl_ok(&["patch", "refresh"]);
    fixture.forkctl_ok(&["patch", "finish"]);
}

pub(crate) fn change_source_patch(fixture: &Fixture, contents: &str) {
    fixture.forkctl_ok(&["patch", "select", "source-change"]);
    fixture.write_file("source.txt", contents);
    git_ok(&fixture.repo, ["add", "source.txt"]);
    fixture.forkctl_ok(&["patch", "refresh", "--rewrite-below"]);
    fixture.forkctl_ok(&["patch", "finish"]);
}

pub(crate) fn advance_upstream(repo: &Path, contents: &str) {
    commit_remote_file(
        repo,
        "upstream",
        "advance-upstream",
        "upstream.txt",
        contents,
        "upstream v2",
    );
}

pub(crate) fn advance_downstream(repo: &Path, contents: &str) {
    commit_remote_file(
        repo,
        "origin",
        "advance-downstream",
        "remote.txt",
        contents,
        "remote advance",
    );
}

pub(crate) fn commit_remote_file(
    repo: &Path,
    remote: &str,
    work_dir: &str,
    relative: &str,
    contents: &str,
    message: &str,
) {
    let url = git_capture_dynamic(repo, &["remote", "get-url", remote]);
    let work = repo.parent().unwrap().join(work_dir);
    git_ok(
        repo.parent().unwrap(),
        ["clone", "--quiet", url.as_str(), work.to_str().unwrap()],
    );
    git_ok(&work, ["config", "user.name", "Forkctl Test"]);
    git_ok(&work, ["config", "user.email", "forkctl@example.com"]);
    write_repo_file(&work, relative, contents);
    let top_level = relative.split('/').next().unwrap();
    git_ok(&work, ["add", top_level]);
    git_ok(&work, ["commit", "--quiet", "-m", message]);
    git_ok(&work, ["push", "--quiet", "origin", "main"]);
}

/// Commits a version bump on a detached head above upstream main and pushes
/// only its tag, the way a release tag sits off the branch it was cut from.
pub(crate) fn tag_off_branch_release(upstream_work: &Path, tag: &str) -> String {
    git_ok(upstream_work, ["checkout", "--quiet", "--detach", "main"]);
    write_repo_file(upstream_work, "VERSION", &format!("{tag}\n"));
    git_ok(upstream_work, ["add", "VERSION"]);
    git_ok(upstream_work, ["commit", "--quiet", "-m", "release"]);
    git_ok(upstream_work, ["tag", "--annotate", tag, "-m", tag]);
    git_ok(upstream_work, ["push", "--quiet", "origin", tag]);
    git_capture(upstream_work, ["rev-parse", "HEAD"])
}

pub(crate) fn remote_proposal_tip(fixture: &Fixture) -> Option<String> {
    git_capture_dynamic(&fixture.repo, &["ls-remote", "origin", PROPOSAL_REF])
        .split_whitespace()
        .next()
        .map(str::to_owned)
}

/// Installs a `pre-receive` hook on the fixture's bare `downstream.git` remote
/// that rejects non-fast-forward updates to `refs/heads/main`, mirroring a
/// non-force-push branch protection rule.
pub(crate) fn install_reject_non_fast_forward_hook(fixture: &Fixture) {
    let hook_path = fixture
        .repo
        .parent()
        .unwrap()
        .join("downstream.git/hooks/pre-receive");
    if let Some(parent) = hook_path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(
        &hook_path,
        indoc! {r#"
            #!/bin/sh
            while read oldrev newrev refname; do
              if [ "$refname" = "refs/heads/main" ] && [ "$oldrev" != "0000000000000000000000000000000000000000" ]; then
                if ! git merge-base --is-ancestor "$oldrev" "$newrev"; then
                  echo "GH013: Cannot force-push to this branch" >&2
                  exit 1
                fi
              fi
            done
        "#},
    )
    .unwrap();
    fs::set_permissions(&hook_path, Permissions::from_mode(0o755)).unwrap();
}

/// Loopback GitHub REST + Smart HTTP test harness backed by the fixture's bare
/// `downstream.git` repository (zero `gh` binary invocations).
pub(crate) struct GitHubHarness {
    pub server: MockGitHub,
    token: Option<String>,
}

impl GitHubHarness {
    /// Points `origin` at `GITHUB_URL` (with `insteadOf` only for `git`
    /// commands like `publish --promote` and `ls-remote`; `forkctl`'s native
    /// GitHub paths talk to `GITHUB_API_URL` / `GITHUB_SERVER_URL`).
    pub(crate) fn install(fixture: &Fixture) -> Self {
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
        let server = MockGitHub::start(bare);
        Self {
            server,
            token: Some("ghp_forkctl_test_token".to_owned()),
        }
    }

    pub(crate) fn fail(&self, op: &str) {
        self.server.fail_op(op);
    }

    pub(crate) fn calls(&self) -> Vec<RecordedCall> {
        self.server.calls()
    }

    pub(crate) fn forkctl(&self, fixture: &Fixture, args: &[&str]) -> Output {
        let mut cmd = forkctl_command(&fixture.repo);
        cmd.args(["--manifest", "patches/fork.yaml"])
            .args(args)
            .env("GITHUB_API_URL", self.server.base_url())
            .env("GITHUB_SERVER_URL", self.server.base_url());
        if let Some(ref token) = self.token {
            cmd.env("GITHUB_TOKEN", token);
        }
        cmd.output().unwrap()
    }

    pub(crate) fn forkctl_with_path(
        &self,
        fixture: &Fixture,
        args: &[&str],
        first: &Path,
    ) -> Output {
        let mut path = env::split_paths(&env::var_os("PATH").unwrap()).collect::<Vec<_>>();
        path.insert(0, first.to_path_buf());
        let mut cmd = forkctl_command(&fixture.repo);
        cmd.args(["--manifest", "patches/fork.yaml"])
            .args(args)
            .env("PATH", env::join_paths(path).unwrap())
            .env("GITHUB_API_URL", self.server.base_url())
            .env("GITHUB_SERVER_URL", self.server.base_url());
        if let Some(ref token) = self.token {
            cmd.env("GITHUB_TOKEN", token);
        }
        cmd.output().unwrap()
    }

    pub(crate) fn forkctl_with_only_path(
        &self,
        fixture: &Fixture,
        args: &[&str],
        only_dir: &Path,
    ) -> Output {
        let mut cmd = forkctl_command(&fixture.repo);
        cmd.args(["--manifest", "patches/fork.yaml"])
            .args(args)
            .env("PATH", only_dir)
            .env("GITHUB_API_URL", self.server.base_url())
            .env("GITHUB_SERVER_URL", self.server.base_url());
        if let Some(ref token) = self.token {
            cmd.env("GITHUB_TOKEN", token);
        }
        cmd.output().unwrap()
    }
}

/// A published stack with one pending change to `source-change` and a loopback
/// GitHub REST + Smart HTTP origin.
pub(crate) fn proposal_fixture() -> (Fixture, GitHubHarness) {
    let fixture = Fixture::new();
    create_source_patch(&fixture, "source-change", "source.txt", "first\n");
    fixture.forkctl_ok(&["publish"]);
    change_source_patch(&fixture, "proposed\n");
    let harness = GitHubHarness::install(&fixture);
    (fixture, harness)
}
