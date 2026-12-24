//! The mounted mise task: proxied output, exit codes, cwd, and completion.

use indoc::indoc;
use rstest::rstest;

use crate::common::mise::MountedCatalog;
use crate::common::{Fixture, assert_success, forkctl_command, git_ok, isolated_command};

#[test]
fn mounted_mise_proxy_preserves_help_output_exit_and_cwd() {
    let fixture = Fixture::new();
    let catalog = MountedCatalog::new(&fixture.repo);

    let direct_help = forkctl_command(&fixture.repo)
        .arg("--help")
        .output()
        .unwrap();
    let mounted_help = catalog.mise(&["run", "--quiet", "fork", "--help"]);
    assert!(mounted_help.status.success());
    assert_eq!(mounted_help.stdout, direct_help.stdout);

    let direct = fixture.api_call(
        "execute",
        &serde_json::json!({"command":"status","arguments":{}}),
    );
    let mounted = catalog.mise(&[
        "run",
        "--quiet",
        "fork",
        "--manifest",
        "patches/fork.yaml",
        "--format",
        "json",
        "status",
    ]);
    assert_eq!(mounted.status.code(), direct.status.code());
    assert_eq!(mounted.stdout, direct.stdout);
    assert_eq!(mounted.stderr, direct.stderr);
}

/// Without `raw`, mise relays each task output line itself in `prefix` output
/// mode, which it uses for several tasks or when the caller sets it, and wraps
/// the line in colour whenever its own colour is on, as `CLICOLOR_FORCE=1`
/// turns it on even into a pipe. The raw task hands the caller exactly what
/// forkctl wrote.
#[test]
fn mounted_task_pipes_json_without_an_escape_byte() {
    let fixture = Fixture::new();
    let catalog = MountedCatalog::new(&fixture.repo);
    let direct = forkctl_command(&fixture.repo)
        .args(["--format", "json", "status"])
        .output()
        .unwrap();
    let mounted = isolated_command(&catalog.repo, "mise")
        .args(["run", "fork", "--format", "json", "status"])
        .env("MISE_TRUSTED_CONFIG_PATHS", &catalog.repo)
        .env("MISE_TASK_OUTPUT", "prefix")
        .env("CLICOLOR_FORCE", "1")
        .env("FORCE_COLOR", "3")
        .env("COLORTERM", "truecolor")
        .env_remove("NO_COLOR")
        .output()
        .unwrap();
    assert!(
        mounted.status.success(),
        "{}",
        String::from_utf8_lossy(&mounted.stderr)
    );
    assert!(
        !mounted.stdout.contains(&0x1b),
        "{}",
        String::from_utf8_lossy(&mounted.stdout)
    );
    assert_eq!(mounted.stdout, direct.stdout);
}

#[rstest]
fn mounted_mise_completion_covers_supported_shells_and_live_candidates(
    #[values("bash", "fish", "nu", "powershell", "zsh")] shell: &str,
) {
    let fixture = Fixture::new();
    let catalog = MountedCatalog::new(&fixture.repo);
    let spec = catalog.mise(&["usage"]);
    assert!(
        spec.status.success(),
        "mise usage failed: {}",
        String::from_utf8_lossy(&spec.stderr)
    );
    fixture.write_bytes("mise-mounted.usage.kdl", &spec.stdout);
    let spec_path = fixture.repo.join("mise-mounted.usage.kdl");

    let commands = catalog.complete(&spec_path, shell, 4, &["mise", "run", "fork", "patch", ""]);
    assert!(
        commands.lines().any(|line| line.starts_with("refresh")),
        "{shell} omitted patch refresh: {commands:?}"
    );

    let patches = catalog.complete(
        &spec_path,
        shell,
        5,
        &["mise", "run", "fork", "patch", "show", "fork"],
    );
    assert!(
        patches.lines().any(|line| line.starts_with("fork-tooling")),
        "{shell} omitted live patch name: {patches:?}"
    );

    let refs = catalog.complete(
        &spec_path,
        shell,
        5,
        &["mise", "run", "fork", "rebase", "--onto", "refs/heads/m"],
    );
    assert!(
        refs.lines().any(|line| line.starts_with("refs/heads/main")),
        "{shell} omitted local ref: {refs:?}"
    );
}

#[test]
fn lefthook_composes_with_mounted_read_only_checks() {
    let fixture = Fixture::new();
    let catalog = MountedCatalog::new(&fixture.repo);
    fixture.write_file(
        "lefthook.yml",
        indoc! {"
            pre-commit:
              commands:
                forkctl-staged:
                  run: mise run --quiet fork check -s
            pre-push:
              commands:
                forkctl-check:
                  run: mise run --quiet fork check -q
        "},
    );
    git_ok(&fixture.repo, ["add", "mise.toml", "lefthook.yml"]);
    let refresh = isolated_command(&fixture.repo, "stg")
        .args(["refresh", "--patch", "fork-tooling", "--index"])
        .output()
        .unwrap();
    assert!(
        refresh.status.success(),
        "bookkeeping refresh failed: {}",
        String::from_utf8_lossy(&refresh.stderr)
    );

    let direct_check = fixture.forkctl(&["--format", "json", "check"]);
    assert_success("direct check before mounted hook", &direct_check);

    let pre_push = catalog.lefthook(&["run", "pre-push"]);
    assert_success("pre-push", &pre_push);

    fixture.write_file("outside.txt", "outside\n");
    git_ok(&fixture.repo, ["add", "outside.txt"]);
    let pre_commit = catalog.lefthook(&["run", "pre-commit"]);
    assert!(!pre_commit.status.success());
    let diagnostics = format!(
        "{}{}",
        String::from_utf8_lossy(&pre_commit.stdout),
        String::from_utf8_lossy(&pre_commit.stderr)
    );
    assert!(
        diagnostics.contains("an active patch is required"),
        "unexpected pre-commit diagnostics: {diagnostics}"
    );
}
