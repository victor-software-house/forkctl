pub(crate) mod github_mock;
pub(crate) mod lifecycle;
#[cfg(unix)]
pub(crate) mod mise;

use std::env;
use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use ctl_core::input::Input;
use indoc::formatdoc;
use insta::Settings;

const SANDBOX_DIR: &str = ".forkctl-test-env";
const FIXED_GIT_DATE: &str = "2001-02-03T04:05:06Z";

#[derive(Clone, Copy)]
enum GitContext {
    Inherit,
    Clear,
}

pub(crate) struct Fixture {
    _directory: tempfile::TempDir,
    pub repo: PathBuf,
    manifest: String,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        Self::new_with_manifest("patches/fork.yaml")
    }

    /// A bootstrapped fixture: `init` created the empty downstream branch at
    /// the base and set tracking, as it does for an operator.
    pub(crate) fn new_with_manifest(manifest: &str) -> Self {
        let mut fixture = Self::fresh_upstream_clone();
        manifest.clone_into(&mut fixture.manifest);
        let args = fixture.bootstrap_args();
        fixture.forkctl_ok(&args.iter().map(String::as_str).collect::<Vec<_>>());
        fixture
    }

    /// A fresh clone of upstream: its `upstream` remote is the clone source,
    /// its `origin` downstream remote is empty, `main` still tracks
    /// `upstream/main`, and `init` has not run.
    pub(crate) fn fresh_upstream_clone() -> Self {
        let directory = tempfile::tempdir().unwrap();
        prepare_sandbox(directory.path());
        let upstream_bare = directory.path().join("upstream.git");
        let downstream_bare = directory.path().join("downstream.git");
        init_bare(directory.path(), &upstream_bare);
        let upstream_work = directory.path().join("upstream-work");
        create_upstream(directory.path(), &upstream_work, &upstream_bare);
        init_bare(directory.path(), &downstream_bare);
        let repo = directory.path().join("consumer");
        git_ok(
            directory.path(),
            [
                "clone",
                "--quiet",
                upstream_bare.to_str().unwrap(),
                repo.to_str().unwrap(),
            ],
        );
        git_ok(&repo, ["remote", "rename", "origin", "upstream"]);
        git_ok(
            &repo,
            ["remote", "add", "origin", downstream_bare.to_str().unwrap()],
        );
        Self {
            _directory: directory,
            repo,
            manifest: "patches/fork.yaml".to_owned(),
        }
    }

    /// The bootstrap `init` invocation every fixture uses.
    pub(crate) fn bootstrap_args(&self) -> Vec<String> {
        let upstream_bare = self.repo.parent().unwrap().join("upstream.git");
        [
            "init",
            "--upstream-remote",
            "upstream",
            "--upstream-url",
            upstream_bare.to_str().unwrap(),
            "--upstream-ref",
            "refs/heads/main",
            "--downstream-remote",
            "origin",
            "--downstream-branch",
            "main",
            "--base",
            "refs/heads/main",
            "--ledger",
            "PATCHES.md",
            "--exports",
            "patches/downstream",
            "--bookkeeping-patch",
            "fork-tooling",
            "--bookkeeping-path",
            "FORK.md",
            "--bookkeeping-path",
            "mise.toml",
            "--bookkeeping-path",
            "lefthook.yml",
            "--required-text",
            "base.txt=base",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }

    pub(crate) fn write_file(&self, relative: &str, contents: &str) {
        self.write_bytes(relative, contents.as_bytes());
    }

    pub(crate) fn write_bytes(&self, relative: &str, bytes: &[u8]) {
        let path = self.repo.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
    }

    pub(crate) fn copy_fixture(&self, fixture_relative: &str, dest_relative: &str) {
        let source = repo_file("tests/fixtures").join(fixture_relative);
        let bytes = fs::read(&source)
            .unwrap_or_else(|error| panic!("read fixture {}: {error}", source.display()));
        self.write_bytes(dest_relative, &bytes);
    }

    pub(crate) fn git_private_path(&self, git_path: &str) -> PathBuf {
        let relative = git_capture_dynamic(&self.repo, &["rev-parse", "--git-path", git_path]);
        let path = PathBuf::from(relative);
        if path.is_absolute() { path } else { self.repo.join(path) }
    }

    pub(crate) fn write_git_private(&self, git_path: &str, contents: &str) -> PathBuf {
        let path = self.git_private_path(git_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, contents).unwrap();
        path
    }

    pub(crate) fn append_git_exclude(&self, entry: &str) {
        let exclude = self.git_private_path("info/exclude");
        if let Some(parent) = exclude.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut excluded = fs::read_to_string(&exclude).unwrap_or_default();
        excluded.push_str(entry);
        excluded.push('\n');
        fs::write(&exclude, excluded).unwrap();
    }

    pub(crate) fn install_hook(&self, name: &str, script: &str) -> PathBuf {
        let hook = self.repo.join(".git/hooks").join(name);
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, script).unwrap();
        make_executable(&hook);
        hook
    }

    pub(crate) fn install_remote_hook(&self, remote: &str, name: &str, script: &str) -> PathBuf {
        let remote_dir = git_capture_dynamic(&self.repo, &["remote", "get-url", remote]);
        let hook = Path::new(&remote_dir).join("hooks").join(name);
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, script).unwrap();
        make_executable(&hook);
        hook
    }

    /// Creates a `git` wrapper script in a sibling directory under the fixture
    /// temp root that runs `guard_clause` before delegating to the real `git`.
    pub(crate) fn write_git_wrapper(&self, dir_name: &str, guard_clause: &str) -> PathBuf {
        let real_git = isolated_command(&self.repo, "sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        assert!(real_git.status.success());
        let real_git = String::from_utf8(real_git.stdout).unwrap();
        let wrapper_dir = self.repo.parent().unwrap().join(dir_name);
        fs::create_dir_all(&wrapper_dir).unwrap();
        let wrapper = wrapper_dir.join("git");
        let script = formatdoc! {
            r#"
            #!/bin/sh
            {guard_clause}
            exec "{real_git}" "$@"
            "#,
            real_git = real_git.trim(),
        };
        fs::write(&wrapper, script).unwrap();
        make_executable(&wrapper);
        wrapper_dir
    }

    /// Creates a minimal PATH directory containing only symlinks to `programs`.
    pub(crate) fn create_tool_bin(&self, dir_name: &str, programs: &[&str]) -> PathBuf {
        let tools = self.repo.parent().unwrap().join(dir_name);
        fs::create_dir_all(&tools).unwrap();
        for program in programs {
            let found = isolated_command(&self.repo, "sh")
                .args(["-c", &format!("command -v {program}")])
                .output()
                .unwrap();
            assert!(found.status.success(), "missing {program} on PATH");
            symlink(
                String::from_utf8(found.stdout).unwrap().trim(),
                tools.join(program),
            )
            .unwrap();
        }
        tools
    }

    pub(crate) fn set_dir_readonly(&self, relative: &str) {
        let dir = self.repo.join(relative);
        fs::set_permissions(&dir, Permissions::from_mode(0o555)).unwrap();
        assert!(
            fs::write(dir.join("probe"), "").is_err(),
            "{relative} accepts writes; run this test as a user without root"
        );
    }

    pub(crate) fn set_dir_writable(&self, relative: &str) {
        let dir = self.repo.join(relative);
        fs::set_permissions(&dir, Permissions::from_mode(0o755)).unwrap();
    }

    pub(crate) fn forkctl(&self, args: &[&str]) -> Output {
        forkctl_command(&self.repo)
            .arg("--manifest")
            .arg(&self.manifest)
            .args(args)
            .output()
            .unwrap()
    }

    pub(crate) fn forkctl_ok(&self, args: &[&str]) -> String {
        let output = self.forkctl(args);
        assert_success(&format!("forkctl {args:?}"), &output);
        String::from_utf8(output.stdout).unwrap()
    }

    pub(crate) fn api_call(&self, mode: &str, request: &serde_json::Value) -> Output {
        let invocation = serde_json::json!({
            "protocol_version": 3,
            "manifest": self.manifest,
            "mode": mode,
            "request": request,
        });
        let mut child = forkctl_command(&self.repo)
            .args(["api", "call"])
            .current_dir(&self.repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(serde_json::to_string(&invocation).unwrap().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

pub(crate) fn empty_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

pub(crate) fn repo_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

pub(crate) fn bare_forkctl() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_forkctl"));
    clear_forkctl_env(&mut command);
    command.env("FORKCTL_NO_UPDATE_CHECK", "1");
    command
}

fn init_bare(directory: &Path, path: &Path) {
    git_ok(
        directory,
        ["init", "--bare", "--quiet", path.to_str().unwrap()],
    );
    git_ok(
        directory,
        [
            "--git-dir",
            path.to_str().unwrap(),
            "symbolic-ref",
            "HEAD",
            "refs/heads/main",
        ],
    );
}

fn create_upstream(directory: &Path, work: &Path, bare: &Path) {
    git_ok(
        directory,
        [
            "init",
            "--quiet",
            "--initial-branch=main",
            work.to_str().unwrap(),
        ],
    );
    fs::write(work.join("base.txt"), "base\n").unwrap();
    git_ok(work, ["add", "base.txt"]);
    git_ok(work, ["commit", "--quiet", "-m", "base"]);
    git_ok(work, ["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(work, ["push", "--quiet", "-u", "origin", "main"]);
}

pub(crate) fn forkctl_command(dir: &Path) -> Command {
    sandboxed_command(dir, env!("CARGO_BIN_EXE_forkctl"), GitContext::Inherit)
}

pub(crate) fn isolated_command(dir: &Path, program: impl AsRef<OsStr>) -> Command {
    sandboxed_command(dir, program, GitContext::Clear)
}

fn sandboxed_command(dir: &Path, program: impl AsRef<OsStr>, git_context: GitContext) -> Command {
    let sandbox = sandbox_path(dir);
    let mise_data_dir = env::var_os("MISE_DATA_DIR").map_or_else(
        || {
            PathBuf::from(env::var_os("HOME").expect("test runner HOME is required"))
                .join(".local/share/mise")
        },
        PathBuf::from,
    );
    let mut command = Command::new(program);
    clear_forkctl_env(&mut command);
    if matches!(git_context, GitContext::Clear) {
        for (key, _) in env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
    }
    command
        .current_dir(dir)
        .env("HOME", sandbox.join("home"))
        .env("XDG_CONFIG_HOME", sandbox.join("xdg-config"))
        .env("XDG_CACHE_HOME", sandbox.join("xdg-cache"))
        .env("XDG_DATA_HOME", sandbox.join("xdg-data"))
        .env("MISE_DATA_DIR", mise_data_dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", sandbox.join("git-global-config"))
        .env("GIT_CONFIG_SYSTEM", sandbox.join("git-system-config"))
        .env("GIT_TEMPLATE_DIR", sandbox.join("git-template"))
        .env("GIT_AUTHOR_NAME", "Forkctl Test")
        .env("GIT_AUTHOR_EMAIL", "forkctl@example.com")
        .env("GIT_COMMITTER_NAME", "Forkctl Test")
        .env("GIT_COMMITTER_EMAIL", "forkctl@example.com")
        .env("GIT_AUTHOR_DATE", FIXED_GIT_DATE)
        .env("GIT_COMMITTER_DATE", FIXED_GIT_DATE)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("TZ", "UTC")
        .env("NO_COLOR", "1");
    command
}

fn prepare_sandbox(root: &Path) {
    let sandbox = root.join(SANDBOX_DIR);
    for directory in [
        "home",
        "xdg-config",
        "xdg-cache",
        "xdg-data",
        "git-template",
    ] {
        fs::create_dir_all(sandbox.join(directory)).unwrap();
    }
    fs::write(sandbox.join("git-global-config"), "").unwrap();
    fs::write(sandbox.join("git-system-config"), "").unwrap();
}

fn sandbox_path(dir: &Path) -> PathBuf {
    dir.ancestors()
        .map(|ancestor| ancestor.join(SANDBOX_DIR))
        .find(|candidate| candidate.is_dir())
        .unwrap_or_else(|| panic!("no forkctl test sandbox above {}", dir.display()))
}

pub(crate) fn assert_success(context: &str, output: &Output) {
    if !output.status.success() {
        let message = formatdoc! {
            "
            {context} failed:
            stdout: {stdout}
            stderr: {stderr}
            ",
            stdout = String::from_utf8_lossy(&output.stdout),
            stderr = String::from_utf8_lossy(&output.stderr),
        };
        panic!("{message}");
    }
}

pub(crate) fn git_ok<const N: usize>(dir: &Path, args: [&str; N]) {
    git_ok_dynamic(dir, &args);
}

pub(crate) fn git_ok_dynamic(repo: &Path, args: &[&str]) {
    let output = isolated_command(repo, "git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert_success(&format!("git {args:?}"), &output);
}

pub(crate) fn capture(repo: &Path, program: &str, args: &[&str]) -> String {
    let output = isolated_command(repo, program)
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub(crate) fn git_capture<const N: usize>(repo: &Path, args: [&str; N]) -> String {
    capture(repo, "git", &args)
}

pub(crate) fn git_capture_dynamic(repo: &Path, args: &[&str]) -> String {
    capture(repo, "git", args)
}

pub(crate) fn stg_capture<const N: usize>(repo: &Path, args: [&str; N]) -> String {
    capture(repo, "stg", &args)
}

pub(crate) fn stg_top_commit(repo: &Path) -> String {
    let top = capture(repo, "stg", &["top"]);
    capture(repo, "stg", &["id", &top])
}

pub(crate) fn stg_ok_dynamic(repo: &Path, args: &[&str]) {
    let output = isolated_command(repo, "stg")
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

pub(crate) fn json_output(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        let message = formatdoc! {
            "
            {error}
            stdout: {stdout}
            stderr: {stderr}
            ",
            stdout = String::from_utf8_lossy(&output.stdout),
            stderr = String::from_utf8_lossy(&output.stderr),
        };
        panic!("{message}");
    })
}

pub(crate) fn read_manifest_json(path: &Path) -> serde_json::Value {
    let contents = fs::read_to_string(path).unwrap();
    Input::new(path.display().to_string(), contents)
        .parse()
        .unwrap()
}

pub(crate) fn snapshot_settings<'a>(
    filters: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Settings {
    let mut settings = Settings::clone_current();
    settings.set_omit_expression(true);
    for (pattern, replacement) in filters {
        settings.add_filter(pattern, replacement);
    }
    settings
}

pub(crate) fn sha_snapshot_settings() -> Settings {
    snapshot_settings([(r"[0-9a-f]{40}", "<sha>")])
}

pub(crate) fn repo_snapshot_settings() -> Settings {
    snapshot_settings([(r"[^\s]*/consumer/", "<repository>/")])
}

pub(crate) fn make_executable(path: &Path) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

/// Every long option reads `FORKCTL_<LONG>`, so a caller's variable would
/// change what a test runs. GitHub auth and endpoint variables are cleared too
/// so ambient developer or CI tokens never leak into tests.
fn clear_forkctl_env(command: &mut Command) {
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("FORKCTL_") {
            command.env_remove(key);
        }
    }
    for key in [
        "GITHUB_TOKEN",
        "GH_TOKEN",
        "GITHUB_API_URL",
        "GITHUB_SERVER_URL",
    ] {
        command.env_remove(key);
    }
}
