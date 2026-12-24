//! The versioned JSON API, JSON Schema contracts, `--input`, and typed errors.

use std::collections::BTreeSet;
use std::io::Write;
use std::process::Stdio;

use rstest::rstest;

use crate::common::{Fixture, bare_forkctl as forkctl, empty_dir, git_ok, repo_file};

#[test]
fn schema_bundle_exposes_all_contracts() {
    let output = forkctl()
        .args(["api", "schema", "--document", "bundle"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let schemas = schema["schemas"].as_object().expect("schemas object");
    let keys: BTreeSet<&str> = schemas.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            "active_state",
            "invocation",
            "manifest",
            "operation",
            "response",
        ])
    );
    assert!(schemas.values().all(serde_json::Value::is_object));
    let manifest_defs = &schema["schemas"]["manifest"]["$defs"];
    insta::assert_json_snapshot!(
        "schema_bundle_contracts_and_check_stage",
        serde_json::json!({
            "contracts": &manifest_defs["Contracts"],
            "check_stage": &manifest_defs["CheckStage"],
        })
    );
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
    let directory = empty_dir();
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
    let document = repo_file("tests/testdata/input/patch.yaml");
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

    fixture.write_file("outside.txt", "outside\n");
    git_ok(&fixture.repo, ["add", "outside.txt"]);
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

    git_ok(&fixture.repo, ["checkout", "-b", "other"]);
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

#[rstest]
#[case::operation_continue("operation.continue", serde_json::json!({}))]
#[case::operation_abort("operation.abort", serde_json::json!({"confirmed": true}))]
fn operation_mutation_without_active_operation_is_a_client_error(
    #[case] command: &str,
    #[case] arguments: serde_json::Value,
) {
    let fixture = Fixture::new();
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

#[test]
fn repository_discovery_failure_is_typed() {
    let directory = empty_dir();
    let invocation = serde_json::json!({
        "protocol_version": 3,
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
    let directory = empty_dir();
    let invocation = serde_json::json!({
        "protocol_version": 3,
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
