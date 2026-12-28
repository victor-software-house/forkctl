use rstest::rstest;
use serde_json::{Value, json};

use super::{JournalCommand, OperationIntent, OperationState, TransitionIntent};
use crate::{manifest::RecoveryEvidence, protocol::OperationErrorDetails};

#[rstest]
#[case(JournalCommand::PatchRefresh)]
#[case(JournalCommand::PatchEdit)]
#[case(JournalCommand::PatchRemove)]
#[case(JournalCommand::PatchDisable)]
#[case(JournalCommand::PatchEnable)]
#[case(JournalCommand::Rebase)]
fn journal_command_as_str_matches_serde_name(#[case] command: JournalCommand) {
    assert_eq!(serde_json::to_value(command).unwrap(), command.as_str());
}

#[rstest]
#[case(JournalCommand::PatchRefresh, "patch_refresh")]
#[case(JournalCommand::PatchEdit, "patch_edit")]
#[case(JournalCommand::PatchRemove, "patch_remove")]
#[case(JournalCommand::PatchDisable, "patch_disable")]
#[case(JournalCommand::PatchEnable, "patch_enable")]
#[case(JournalCommand::Rebase, "rebase")]
fn operation_error_details_serializes_snake_case_command(
    #[case] command: JournalCommand,
    #[case] expected: &str,
) {
    let operation = OperationState {
        schema: 1,
        id: "op-1".into(),
        command,
        phase: "removing".into(),
        started_at_unix_ms: 0,
        expected_remote_sha: "abc".into(),
        old_base: "abc".into(),
        old_tip: "def".into(),
        old_patches: Vec::new(),
        recovery: RecoveryEvidence {
            tag: "refs/tags/recovery".into(),
            tag_object: "123".into(),
            old_base: "abc".into(),
            old_tip: "def".into(),
        },
        publication_recovery: None,
        intent: None,
        target: None,
        new_base: None,
        new_tip: None,
        report: None,
        next_actions: Vec::new(),
    };
    let value = serde_json::to_value(OperationErrorDetails(operation)).unwrap();
    assert_eq!(value.get("command").and_then(Value::as_str), Some(expected));
}

#[test]
fn operation_intent_deserializes_legacy_transition_shape() {
    let legacy = json!({
        "action": "transition",
        "patch": {
            "name": "keep-foo",
            "layer": "source",
            "purpose": "Keep foo",
            "upstream_status": "local-only",
            "drop_when": "never",
            "scope": ["src/foo.rs"],
            "checks": []
        },
        "commit": "deadbeef",
        "position": 1,
        "reason": "paused"
    });
    let intent: OperationIntent =
        serde_json::from_value(legacy).expect("legacy transition intent must deserialize");
    let OperationIntent::Transition(transition) = intent else {
        panic!("expected Transition intent");
    };
    assert!(matches!(
        transition,
        TransitionIntent::Legacy {
            patch: _,
            commit: _,
            position: _,
            reason: _,
        }
    ));
    let recovery = RecoveryEvidence {
        tag: "refs/tags/recovery".into(),
        tag_object: "123".into(),
        old_base: "abc".into(),
        old_tip: "def".into(),
    };
    let record = transition.into_disabled_patch(recovery);
    assert_eq!(record.patch.name, "keep-foo");
    assert_eq!(record.commit, "deadbeef");
    assert_eq!(record.position, 1);
    assert_eq!(record.reason, "paused");
    assert_eq!(record.recovery.tag, "refs/tags/recovery");
}
