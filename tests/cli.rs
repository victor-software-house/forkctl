//! The command-line surface: arguments, output formats, and typed errors.

mod support;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use support::Fixture;

fn forkctl() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_forkctl"));
    support::clear_forkctl_env(&mut command);
    command.env("FORKCTL_NO_UPDATE_CHECK", "1");
    command
}

fn max_line_width(bytes: &[u8]) -> usize {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or_default()
}

#[test]
fn pretty_output_respects_terminal_width() {
    for width in [40, 80, 120] {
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

    let fixture = Fixture::new();
    let table = forkctl()
        .env("COLUMNS", "60")
        .args(["--color", "never", "--format", "pretty", "patch", "list"])
        .current_dir(&fixture.repo)
        .output()
        .unwrap();
    assert!(table.status.success());
    assert!(max_line_width(&table.stdout) <= 60);

    let directory = tempfile::tempdir().unwrap();
    let error = forkctl()
        .env("COLUMNS", "40")
        .args(["--color", "never", "--format", "pretty", "status"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(max_line_width(&error.stderr) <= 40);
}

#[test]
fn narrow_help_preserves_complete_tokens() {
    for width in [40, 50, 60] {
        let root = forkctl()
            .env("COLUMNS", width.to_string())
            .args(["--color", "never", "--help"])
            .output()
            .unwrap();
        assert!(root.status.success());
        let root = String::from_utf8(root.stdout).unwrap();
        for token in ["--manifest", "FORKCTL_MANIFEST", "patches/fork.yaml"] {
            assert!(root.contains(token), "{width}-column help split {token:?}");
        }

        let patch = forkctl()
            .env("COLUMNS", width.to_string())
            .args(["--color", "never", "patch", "create", "--help"])
            .output()
            .unwrap();
        assert!(patch.status.success());
        let patch = String::from_utf8(patch.stdout).unwrap();
        for token in ["--upstream-status", "[source|tooling]", "--check-glob"] {
            assert!(patch.contains(token), "{width}-column help split {token:?}");
        }
    }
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

#[test]
fn skill_stub_topics_and_describe_work_outside_a_repository() {
    let directory = tempfile::tempdir().unwrap();
    let stub = forkctl()
        .args(["skill", "--stub"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        stub.status.success(),
        "{}",
        String::from_utf8_lossy(&stub.stderr)
    );
    assert_eq!(stub.stderr, b"");
    let stub_text = String::from_utf8(stub.stdout).unwrap();
    let frontmatter: Vec<&str> = stub_text
        .lines()
        .skip(1)
        .take_while(|line| *line != "---")
        .collect();
    assert_eq!(stub_text.lines().next(), Some("---"), "{stub_text}");
    assert_eq!(
        frontmatter.first().copied(),
        Some("name: forkctl"),
        "{stub_text}"
    );
    assert!(
        frontmatter
            .iter()
            .all(|line| !line.starts_with("version:") && !line.starts_with("stub-version:")),
        "stub frontmatter must omit version keys: {stub_text}"
    );

    let tier2 = forkctl()
        .arg("skill")
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        tier2.status.success(),
        "{}",
        String::from_utf8_lossy(&tier2.stderr)
    );
    let tier2_text = String::from_utf8(tier2.stdout).unwrap();
    assert_eq!(tier2_text.lines().next(), Some("# forkctl"), "{tier2_text}");

    let topic = forkctl()
        .args(["skill", "patches"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        topic.status.success(),
        "{}",
        String::from_utf8_lossy(&topic.stderr)
    );
    let topic_text = String::from_utf8(topic.stdout).unwrap();
    assert_eq!(
        topic_text.lines().next(),
        Some("# forkctl skill: patches"),
        "{topic_text}"
    );

    let describe = forkctl()
        .args(["describe", "--json"])
        .current_dir(directory.path())
        .output()
        .unwrap();
    assert!(
        describe.status.success(),
        "{}",
        String::from_utf8_lossy(&describe.stderr)
    );
    let schema: serde_json::Value = serde_json::from_slice(&describe.stdout).unwrap();
    assert_eq!(schema["name"], "forkctl");
}

/// Every long option reads `FORKCTL_<LONG>`, and the command line wins over
/// the variable.
#[test]
fn variables_set_flags_under_the_command_line() {
    let fixture = Fixture::new();
    let json = support::forkctl_command(&fixture.repo)
        .arg("status")
        .env("FORKCTL_FORMAT", "json")
        .output()
        .unwrap();
    assert!(json.status.success());
    let response: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(response["command"], "status");

    let pretty = support::forkctl_command(&fixture.repo)
        .args(["--format", "pretty", "--color", "never", "status"])
        .env("FORKCTL_FORMAT", "json")
        .output()
        .unwrap();
    assert!(pretty.status.success());
    assert!(serde_json::from_slice::<serde_json::Value>(&pretty.stdout).is_err());
}

#[test]
fn manifest_variable_selects_the_manifest() {
    let fixture = Fixture::new_with_manifest("patches/other.yaml");
    let selected = support::forkctl_command(&fixture.repo)
        .args(["--format", "json", "status"])
        .env("FORKCTL_MANIFEST", "patches/other.yaml")
        .output()
        .unwrap();
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stdout)
    );

    let default = support::forkctl_command(&fixture.repo)
        .args(["--format", "json", "status"])
        .output()
        .unwrap();
    assert!(!default.status.success());
}

#[test]
fn quiet_suppresses_successful_human_output_only() {
    let fixture = Fixture::new();
    let output = support::forkctl_command(&fixture.repo)
        .args(["--quiet", "status"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"");

    let json = support::forkctl_command(&fixture.repo)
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
fn schema_bundle_exposes_all_contracts() {
    let output = forkctl()
        .args(["api", "schema", "--document", "bundle"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(schema.to_string().contains("required_text"));
    assert!(schema.to_string().contains("allow_base"));
    for key in [
        "manifest",
        "invocation",
        "response",
        "active_state",
        "operation",
    ] {
        assert!(schema["schemas"][key].is_object(), "missing {key}");
    }
    let schema_text = schema.to_string();
    assert!(
        schema_text.contains("complete applied stack, in a disposable clone with no origin remote")
    );
    assert!(!schema_text.contains("complete applied stack, in the repository itself"));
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
    let task =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tasks/fork/fork")).unwrap();
    assert!(
        task.contains(&ctl_core::mount_directives("fork")),
        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        "task lacks ctl-core's mount directives:\n{task}"
    );
}

#[test]
fn completion_registration_covers_every_supported_shell() {
    for (shell, marker) in [
        ("bash", "COMPLETE=\"bash\""),
        ("elvish", "COMPLETE=\"elvish\""),
        ("fish", "COMPLETE=fish"),
        ("nu", "usage complete-word"),
        ("powershell", "$env:COMPLETE = \"powershell\""),
        ("zsh", "COMPLETE=\"zsh\""),
    ] {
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
}

#[test]
fn completion_shell_aliases_parse_to_the_same_shell() {
    for (alias, shell) in [("nushell", "nu"), ("pwsh", "powershell")] {
        let aliased = forkctl().args(["completion", alias]).output().unwrap();
        let named = forkctl().args(["completion", shell]).output().unwrap();
        assert!(aliased.status.success(), "completion failed for {alias}");
        assert_eq!(aliased.stderr, b"");
        assert_eq!(aliased.stdout, named.stdout, "{alias} differs from {shell}");
    }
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
    // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
    assert_eq!(candidates.stdout, b"fork-tooling\nlive-completion-patch\n");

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

/// Agent shells force colour through `CLICOLOR_FORCE`, `FORCE_COLOR`, and
/// `COLORTERM`. JSON output, a JSON error, and a parse error under
/// `--format json` stay plain whatever they say, so `jq` never sees an ESC. A
/// response is the one document on stdout; a parse error is ctl-core's
/// envelope on stderr.
#[test]
fn json_output_holds_no_escape_byte_under_forced_colour() {
    let fixture = Fixture::new();
    let cases: [(&[&str], bool, bool); 4] = [
        (&["status", "--format", "json"], true, true),
        (
            &["patch", "select", "missing-patch", "--format", "json"],
            false,
            true,
        ),
        (&["status", "--bogus", "--format", "json"], false, false),
        (&["--format=json", "nosuchverb"], false, false),
    ];
    for (args, succeeds, on_stdout) in cases {
        let output = support::forkctl_command(&fixture.repo)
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
        let (document, other) = if on_stdout {
            (&output.stdout, &output.stderr)
        } else {
            (&output.stderr, &output.stdout)
        };
        assert!(other.is_empty(), "{args:?}: the other stream is not empty");
        let value: serde_json::Value = serde_json::from_slice(document)
            .unwrap_or_else(|error| panic!("{args:?}: the document is not JSON: {error}"));
        assert_eq!(output.status.success(), succeeds, "{args:?}: {value}");
        assert_eq!(value["error"].is_object(), !succeeds, "{args:?}: {value}");
    }
}

/// ctl-core writes a result whose outcome is an error to stderr. A response
/// under `--format json` is still the one document on stdout.
#[test]
fn a_failed_request_under_json_is_one_document_on_stdout() {
    let fixture = Fixture::new();
    let output = fixture.forkctl(&["patch", "show", "missing", "--format", "json"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"");
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["status"], "error");
    assert_eq!(response["command"], "patch.show");
}

/// `api call` always answers on stdout, including a request it refuses.
#[test]
fn an_unsupported_protocol_version_is_one_error_response_on_stdout() {
    let directory = tempfile::tempdir().unwrap();
    let invocation = serde_json::json!({
        "protocol_version": 1,
        "mode": "execute",
        "request": {"command":"status","arguments":{}}
    });
    let mut child = forkctl()
        .args(["api", "call"])
        .current_dir(directory.path())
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
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"");
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "unsupported_protocol");
}

/// Every command takes its arguments from `--input`. A document sets the
/// same plan as the flags it stands for.
#[test]
fn patch_create_reads_its_arguments_from_an_input_document() {
    let fixture = Fixture::new();
    let flags = fixture.forkctl_ok(&[
        "patch",
        "create",
        "--dry-run",
        "--format",
        "json",
        "document-patch",
        "--layer",
        "source",
        "--purpose",
        "Show that a document sets the arguments of a command.",
        "--upstream-status",
        "not-submitted",
        "--drop-when",
        "Upstream takes the change.",
        "--scope",
        "src/**",
        "--scope",
        "tests/**",
    ]);
    let document = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testdata/input/patch.yaml");
    let from_document = fixture.forkctl_ok(&[
        "patch",
        "create",
        "--dry-run",
        "--format",
        "json",
        "--input",
        document.to_str().unwrap(),
    ]);
    assert_eq!(from_document, flags);
    insta::with_settings!({
        filters => vec![(r#""[^"]*/consumer/"#, r#""<repository>/"#)],
        omit_expression => true,
    }, {
        insta::assert_snapshot!(from_document);
    });

    fixture.forkctl_ok(&[
        "patch",
        "create",
        "--format",
        "json",
        "--input",
        document.to_str().unwrap(),
    ]);
    let show = fixture.forkctl_ok(&["patch", "show", "document-patch", "--format", "json"]);
    let show: serde_json::Value = serde_json::from_str(&show).unwrap();
    let patch = &show["result"]["patch"];
    assert_eq!(patch["name"], "document-patch", "{show}");
    assert_eq!(patch["layer"], "source", "{show}");
    assert_eq!(
        patch["purpose"], "Show that a document sets the arguments of a command.",
        "{show}"
    );
    assert_eq!(patch["upstream_status"], "not-submitted", "{show}");
    assert_eq!(patch["drop_when"], "Upstream takes the change.", "{show}");
    assert_eq!(
        patch["scope"],
        serde_json::json!(["src/**", "tests/**"]),
        "{show}"
    );
}

#[test]
fn api_domain_errors_are_typed_at_the_boundary() {
    let fixture = Fixture::new();

    let missing = fixture.api_call(
        "execute",
        &serde_json::json!({
            "command":"patch.select",
            "arguments":{"patch":"missing-patch"}
        }),
    );
    assert!(!missing.status.success());
    let missing: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing["error"]["code"], "patch_not_found");
    assert_eq!(missing["error"]["details"]["type"], "patch");
    assert_eq!(missing["error"]["details"]["requested"], "missing-patch");

    fs::write(fixture.repo.join("outside.txt"), "outside\n").unwrap();
    support::git_ok(&fixture.repo, ["add", "outside.txt"]);
    let staged = fixture.api_call(
        "execute",
        &serde_json::json!({
            "command":"check",
            "arguments":{"scope":"staged","patch":"fork-tooling"}
        }),
    );
    assert!(!staged.status.success());
    let staged: serde_json::Value = serde_json::from_slice(&staged.stdout).unwrap();
    assert_eq!(staged["error"]["code"], "staged_scope_violation");
    assert_eq!(staged["error"]["details"]["type"], "paths");
    assert_eq!(staged["error"]["details"]["patch"], "fork-tooling");
    assert_eq!(staged["error"]["details"]["paths"][0], "outside.txt");
}

#[test]
fn mutation_preconditions_are_typed_client_errors() {
    let fixture = Fixture::new();

    let duplicate = fixture.api_call(
        "execute",
        &serde_json::json!({
            "command":"patch.create",
            "arguments":{
                "name":"fork-tooling",
                "layer":"tooling",
                "purpose":"duplicate patch",
                "upstream_status":"not-submitted",
                "drop_when":"never",
                "scope":["FORK.md"]
            }
        }),
    );
    assert!(!duplicate.status.success());
    let duplicate: serde_json::Value = serde_json::from_slice(&duplicate.stdout).unwrap();
    assert_eq!(duplicate["error"]["code"], "invalid_request");
    assert_eq!(duplicate["error"]["details"]["type"], "request");
    assert_eq!(
        duplicate["error"]["message"],
        "patch already exists: fork-tooling"
    );

    for (command, arguments) in [
        ("operation.continue", serde_json::json!({})),
        ("operation.abort", serde_json::json!({"confirmed": true})),
    ] {
        let missing_operation = fixture.api_call(
            "execute",
            &serde_json::json!({"command": command, "arguments": arguments}),
        );
        assert!(!missing_operation.status.success());
        let missing_operation: serde_json::Value =
            serde_json::from_slice(&missing_operation.stdout).unwrap();
        assert_eq!(missing_operation["error"]["code"], "invalid_request");
        assert_eq!(missing_operation["error"]["details"]["type"], "request");
        assert_eq!(
            missing_operation["error"]["message"],
            "no forkctl operation is in progress"
        );
    }

    support::git_ok(&fixture.repo, ["checkout", "-b", "other"]);
    let wrong_branch = fixture.api_call(
        "execute",
        &serde_json::json!({
            "command":"patch.edit",
            "arguments":{"patch":"fork-tooling","purpose":"new purpose"}
        }),
    );
    assert!(!wrong_branch.status.success());
    let wrong_branch: serde_json::Value = serde_json::from_slice(&wrong_branch.stdout).unwrap();
    assert_eq!(wrong_branch["error"]["code"], "invalid_request");
    assert_eq!(wrong_branch["error"]["details"]["type"], "request");
    assert_eq!(
        wrong_branch["error"]["message"],
        "current branch is other, expected main"
    );
}

#[test]
fn repository_discovery_failure_is_typed() {
    let directory = tempfile::tempdir().unwrap();
    let invocation = serde_json::json!({
        "protocol_version": 2,
        "mode": "execute",
        "request": {"command":"status","arguments":{}}
    });
    let mut child = forkctl()
        .args(["api", "call"])
        .current_dir(directory.path())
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
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stderr, b"");
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "repository_not_found");
}

#[test]
fn dynamic_candidates_fail_silently_outside_a_repository() {
    let directory = tempfile::tempdir().unwrap();
    for candidate_type in ["patch", "ref", "remote"] {
        let output = forkctl()
            .args(["__candidates", candidate_type])
            .current_dir(directory.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "candidate lookup failed for {candidate_type}"
        );
        assert_eq!(
            output.stdout, b"",
            "candidate lookup printed for {candidate_type}"
        );
        assert_eq!(
            output.stderr, b"",
            "candidate lookup warned for {candidate_type}"
        );
    }
}

#[test]
fn short_and_long_check_flags_have_api_parity() {
    let fixture = Fixture::new();
    let short = fixture.forkctl(&["--format", "json", "check", "-s"]);
    let long = fixture.forkctl(&["--format", "json", "check", "--staged"]);
    assert!(short.status.success());
    assert_eq!(short.stdout, long.stdout);
}

#[test]
fn cli_and_api_execute_the_same_status_handler() {
    let fixture = Fixture::new();
    let cli = fixture.forkctl(&["--format", "json", "status"]);
    assert!(cli.status.success());
    let api = fixture.api_call(
        "execute",
        &serde_json::json!({"command":"status","arguments":{}}),
    );
    assert!(api.status.success());
    assert_eq!(api.stderr, b"");
    let cli: serde_json::Value = serde_json::from_slice(&cli.stdout).unwrap();
    let api: serde_json::Value = serde_json::from_slice(&api.stdout).unwrap();
    assert_eq!(cli["result"], api["result"]);
}

#[test]
fn domain_failure_is_one_json_error_with_empty_stderr() {
    let directory = tempfile::tempdir().unwrap();
    let invocation = serde_json::json!({
        "protocol_version": 2,
        "mode": "execute",
        "request": {"command":"check","arguments":{"scope":"repository"}}
    });
    let mut child = forkctl()
        .args(["api", "call"])
        .current_dir(directory.path())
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
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stderr, b"");
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["status"], "error");
    assert_eq!(response["command"], "check");
}

#[test]
fn old_command_and_aliases_are_rejected() {
    for args in [
        vec!["verify"],
        vec!["new", "x"],
        vec!["init", "--required-text", "missing-separator"],
    ] {
        let output = forkctl().args(args).output().unwrap();
        assert!(!output.status.success());
    }
}

#[test]
fn read_only_command_rejects_plan_mode() {
    let fixture = Fixture::new();
    let output = fixture.api_call(
        "plan",
        &serde_json::json!({"command":"status","arguments":{}}),
    );
    assert!(!output.status.success());
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "invalid_request");
    assert_eq!(response["error"]["details"]["type"], "request");
}
