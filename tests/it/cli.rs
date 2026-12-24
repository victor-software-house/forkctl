//! The command-line surface: help wrapping, completions, colour policy, and
//! flags.

use std::path::Path;
use std::process::Output;
use std::{fs, str};

use indoc::{formatdoc, indoc};
use rstest::rstest;

use crate::common::{Fixture, bare_forkctl as forkctl, empty_dir, forkctl_command, repo_file};

fn max_line_width(bytes: &[u8]) -> usize {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or_default()
}

#[rstest]
fn pretty_help_respects_terminal_width(#[values(40, 80, 120)] width: usize) {
    let help = forkctl()
        .env("COLUMNS", width.to_string())
        .args(["--color", "never", "patch", "refresh", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(
        max_line_width(&help.stdout) <= width,
        "help exceeded {width} columns"
    );
}

#[test]
fn pretty_table_and_error_respect_terminal_width() {
    let fixture = Fixture::new();
    let table = forkctl()
        .env("COLUMNS", "60")
        .args(["--color", "never", "--format", "pretty", "patch", "list"])
        .current_dir(&fixture.repo)
        .output()
        .unwrap();
    assert!(table.status.success());
    assert!(max_line_width(&table.stdout) <= 60);

    let directory = empty_dir();
    let error = forkctl()
        .env("COLUMNS", "40")
        .args(["--color", "never", "--format", "pretty", "status"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(max_line_width(&error.stderr) <= 40);
}

#[rstest]
fn narrow_root_help_preserves_complete_tokens(
    #[values(40, 50, 60)] width: usize,
    #[values("--manifest", "FORKCTL_MANIFEST", "patches/fork.yaml")] token: &str,
) {
    let root = forkctl()
        .env("COLUMNS", width.to_string())
        .args(["--color", "never", "--help"])
        .output()
        .unwrap();
    assert!(root.status.success());
    let root = String::from_utf8(root.stdout).unwrap();
    assert!(root.contains(token), "{width}-column help split {token:?}");
}

#[rstest]
fn narrow_patch_create_help_preserves_complete_tokens(
    #[values(40, 50, 60)] width: usize,
    #[values("--upstream-status", "[source|tooling]", "--check-glob")] token: &str,
) {
    let patch = forkctl()
        .env("COLUMNS", width.to_string())
        .args(["--color", "never", "patch", "create", "--help"])
        .output()
        .unwrap();
    assert!(patch.status.success());
    let patch = String::from_utf8(patch.stdout).unwrap();
    assert!(patch.contains(token), "{width}-column help split {token:?}");
}

fn complete_in(directory: &Path, words: &[&str], index: usize) -> Output {
    forkctl()
        .env("COMPLETE", "bash")
        .env("_CLAP_COMPLETE_INDEX", index.to_string())
        .arg("--")
        .args(words)
        .current_dir(directory)
        .output()
        .unwrap()
}

#[test]
fn version_reports_package_version() {
    let output = forkctl().arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("forkctl {}", env!("CARGO_PKG_VERSION"))
    );
}

/// Every long option reads `FORKCTL_<LONG>`, and the command line wins over
/// the variable.
#[test]
fn variables_set_flags_under_the_command_line() {
    let fixture = Fixture::new();
    let json = forkctl_command(&fixture.repo)
        .arg("status")
        .env("FORKCTL_FORMAT", "json")
        .output()
        .unwrap();
    assert!(json.status.success());
    let response: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(response["command"], "status");

    let pretty = forkctl_command(&fixture.repo)
        .args(["--format", "pretty", "--color", "never", "status"])
        .env("FORKCTL_FORMAT", "json")
        .output()
        .unwrap();
    assert!(pretty.status.success());
    let parse_error = serde_json::from_slice::<serde_json::Value>(&pretty.stdout).unwrap_err();
    assert!(parse_error.is_syntax(), "{parse_error}");
}

#[test]
fn manifest_variable_selects_the_manifest() {
    let fixture = Fixture::new_with_manifest("patches/other.yaml");
    let selected = forkctl_command(&fixture.repo)
        .args(["--format", "json", "status"])
        .env("FORKCTL_MANIFEST", "patches/other.yaml")
        .output()
        .unwrap();
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stdout)
    );

    let default = forkctl_command(&fixture.repo)
        .args(["--format", "json", "status"])
        .output()
        .unwrap();
    assert!(!default.status.success());
}

#[test]
fn quiet_suppresses_successful_human_output_only() {
    let fixture = Fixture::new();
    let output = forkctl_command(&fixture.repo)
        .args(["--quiet", "status"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"");

    let json = forkctl_command(&fixture.repo)
        .args(["--format", "json", "status"])
        .output()
        .unwrap();
    assert!(json.status.success());
    assert_eq!(json.stderr, b"");
    assert!(!json.stdout.contains(&b'\x1b'));
    let response: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(response["status"], "success");
    assert_eq!(response["command"], "status");
}

#[test]
fn usage_spec_is_the_mounted_fork_grammar() {
    let output = forkctl().arg("--usage-spec=fork").output().unwrap();
    assert!(output.status.success());
    let spec = String::from_utf8(output.stdout).unwrap();
    insta::with_settings!({
        filters => vec![(r#"version "[^"]+""#, r#"version "<version>""#)],
        omit_expression => true,
    }, {
        insta::assert_snapshot!(spec);
    });
}

#[test]
fn usage_spec_bare_defaults_to_fork() {
    let output = forkctl().arg("--usage-spec").output().unwrap();
    assert!(output.status.success());
    let fork =
        String::from_utf8(forkctl().arg("--usage-spec=fork").output().unwrap().stdout).unwrap();
    let bare = String::from_utf8(output.stdout).unwrap();
    assert_eq!(bare, fork);
}

#[test]
fn task_mount_directives_are_ctl_core() {
    let task = fs::read_to_string(repo_file("tasks/fork/fork")).unwrap();
    if !task.contains(&ctl_core::mount_directives("fork")) {
        let message = formatdoc! {"
            task lacks ctl-core's mount directives:
            {task}
        "};
        panic!("{message}");
    }
}

#[rstest]
#[case::bash("bash", r#"COMPLETE="bash""#)]
#[case::elvish("elvish", r#"COMPLETE="elvish""#)]
#[case::fish("fish", "COMPLETE=fish")]
#[case::nu("nu", "usage complete-word")]
#[case::powershell("powershell", r#"$env:COMPLETE = "powershell""#)]
#[case::zsh("zsh", r#"COMPLETE="zsh""#)]
fn completion_registration_covers_every_supported_shell(#[case] shell: &str, #[case] marker: &str) {
    let output = forkctl().args(["completion", shell]).output().unwrap();
    assert!(output.status.success(), "completion failed for {shell}");
    assert_eq!(output.stderr, b"");

    let quiet = forkctl()
        .args(["--quiet", "completion", shell])
        .output()
        .unwrap();
    assert!(
        quiet.status.success(),
        "quiet completion failed for {shell}"
    );
    assert_eq!(quiet.stderr, b"");
    assert_eq!(quiet.stdout, output.stdout);

    let script = String::from_utf8(output.stdout).unwrap();
    assert!(
        script.contains(marker),
        "{shell} registration lacks {marker:?}"
    );
}

#[rstest]
#[case::nushell("nushell", "nu")]
#[case::pwsh("pwsh", "powershell")]
fn completion_shell_aliases_parse_to_the_same_shell(#[case] alias: &str, #[case] shell: &str) {
    let aliased = forkctl().args(["completion", alias]).output().unwrap();
    let named = forkctl().args(["completion", shell]).output().unwrap();
    assert!(aliased.status.success(), "completion failed for {alias}");
    assert_eq!(aliased.stderr, b"");
    assert_eq!(aliased.stdout, named.stdout, "{alias} differs from {shell}");
}

#[test]
fn direct_completion_includes_live_patch_names() {
    let fixture = Fixture::new();
    fixture.forkctl_ok(&[
        "patch",
        "create",
        "live-completion-patch",
        "--layer",
        "source",
        "--purpose",
        "completion proof",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "upstream accepts it",
        "--scope",
        "src/**",
    ]);

    let candidates = fixture.forkctl(&["__candidates", "patch"]);
    assert!(candidates.status.success());
    assert_eq!(candidates.stderr, b"");
    assert_eq!(
        str::from_utf8(&candidates.stdout).unwrap(),
        indoc! {"
            fork-tooling
            live-completion-patch
        "}
    );

    let quiet_candidates = fixture.forkctl(&["--quiet", "__candidates", "patch"]);
    assert!(quiet_candidates.status.success());
    assert_eq!(quiet_candidates.stderr, b"");
    assert_eq!(quiet_candidates.stdout, candidates.stdout);

    let output = complete_in(&fixture.repo, &["forkctl", "patch", "show", "live"], 3);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "live-completion-patch"
    );
}

#[test]
fn direct_completion_includes_local_refs_and_remotes() {
    let fixture = Fixture::new();

    let refs = complete_in(
        &fixture.repo,
        &["forkctl", "rebase", "--onto", "refs/heads/m"],
        3,
    );
    assert!(refs.status.success());
    assert!(
        String::from_utf8(refs.stdout)
            .unwrap()
            .lines()
            .any(|value| value == "refs/heads/main")
    );

    let remotes = complete_in(
        &fixture.repo,
        &["forkctl", "init", "--upstream-remote", "up"],
        3,
    );
    assert!(remotes.status.success());
    assert!(
        String::from_utf8(remotes.stdout)
            .unwrap()
            .lines()
            .any(|value| value == "upstream")
    );
}

#[derive(Clone, Copy)]
enum ExpectedOutcome {
    Success,
    Failure,
}

#[derive(Clone, Copy)]
enum JsonStream {
    Stdout,
    Stderr,
}

/// Agent shells force colour through `CLICOLOR_FORCE`, `FORCE_COLOR`, and
/// `COLORTERM`. JSON output, a JSON error, and a parse error under
/// `--format json` stay plain whatever they say, so `jq` never sees an ESC. A
/// response is the one document on stdout; a parse error is ctl-core's
/// envelope on stderr.
#[rstest]
#[case::status_success(
    &["status", "--format", "json"],
    ExpectedOutcome::Success,
    JsonStream::Stdout
)]
#[case::domain_error(
    &["patch", "select", "missing-patch", "--format", "json"],
    ExpectedOutcome::Failure,
    JsonStream::Stdout
)]
#[case::unknown_flag(
    &["status", "--bogus", "--format", "json"],
    ExpectedOutcome::Failure,
    JsonStream::Stderr
)]
#[case::unknown_verb(
    &["--format=json", "nosuchverb"],
    ExpectedOutcome::Failure,
    JsonStream::Stderr
)]
fn json_output_holds_no_escape_byte_under_forced_colour(
    #[case] args: &[&str],
    #[case] outcome: ExpectedOutcome,
    #[case] stream: JsonStream,
) {
    let fixture = Fixture::new();
    let output = forkctl_command(&fixture.repo)
        .args(args)
        .env("CLICOLOR_FORCE", "1")
        .env("FORCE_COLOR", "3")
        .env("COLORTERM", "truecolor")
        .env_remove("NO_COLOR")
        .output()
        .unwrap();
    assert!(
        !output.stdout.contains(&0x1b) && !output.stderr.contains(&0x1b),
        "{args:?}: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let (document, other) = match stream {
        JsonStream::Stdout => (&output.stdout, &output.stderr),
        JsonStream::Stderr => (&output.stderr, &output.stdout),
    };
    assert!(other.is_empty(), "{args:?}: the other stream is not empty");
    let value: serde_json::Value = serde_json::from_slice(document)
        .unwrap_or_else(|error| panic!("{args:?}: the document is not JSON: {error}"));
    let succeeds = matches!(outcome, ExpectedOutcome::Success);
    assert_eq!(output.status.success(), succeeds, "{args:?}: {value}");
    assert_eq!(value["error"].is_object(), !succeeds, "{args:?}: {value}");
}

#[rstest]
fn dynamic_candidates_fail_silently_outside_a_repository(
    #[values("patch", "ref", "remote")] subject: &str,
) {
    let directory = empty_dir();
    let output = forkctl()
        .args(["__candidates", subject])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "candidate lookup failed for {subject}"
    );
    assert_eq!(output.stdout, b"", "candidate lookup printed for {subject}");
    assert_eq!(output.stderr, b"", "candidate lookup warned for {subject}");
}

#[rstest]
#[case::verify(&["verify"])]
#[case::new(&["new", "x"])]
#[case::missing_required_text_separator(&["init", "--required-text", "missing-separator"])]
fn old_command_and_aliases_are_rejected(#[case] args: &[&str]) {
    let output = forkctl().args(args).output().unwrap();
    assert!(!output.status.success());
}
