mod reports;

use ctl_core::{ColorMode, RenderOptions};
use indoc::indoc;
use insta::assert_snapshot;
use rstest::rstest;

use super::{present_response, present_result};
use crate::{
    manifest::{BaseTarget, Contracts, Patch, PatchLayer, RecoveryEvidence, TargetForm},
    protocol::{
        ApiResponse, CaptureSource, CheckResult, CheckScope, CommandResult, ContractEditResult,
        ExecutionMode, InitResult, MutationPlan, Notice, NoticeCode, NoticeDetails,
        OperationAbortResult, OperationContinueResult, Outcome, PatchCreateResult, PatchEditResult,
        PatchFinishResult, PatchListResult, PatchRefreshResult, PatchSelectResult,
        PatchTransitionResult, RebaseRecovery, RebaseResult, UpgradeResult,
    },
    state::{ActivePatchState, JournalCommand, OperationState},
};

fn empty_patch_list() -> CommandResult {
    CommandResult::PatchList(PatchListResult {
        patches: Vec::new(),
        active_patch: None,
    })
}

fn sample_check() -> CheckResult {
    CheckResult {
        scope: CheckScope::Repository,
        ok: true,
        patch: None,
        checked_paths: Vec::new(),
        rejected_paths: Vec::new(),
        findings: Vec::new(),
        canonical_base: None,
        stack_base: None,
        patch_count: Some(1),
        declared_checks: Some(0),
        source_tree: None,
    }
}

fn sample_patch() -> Patch {
    Patch {
        name: "brand-theme".to_owned(),
        layer: PatchLayer::Source,
        purpose: "downstream branding".to_owned(),
        upstream_status: "local-only".to_owned(),
        drop_when: "never".to_owned(),
        trailers: Vec::new(),
        scope: vec!["src/**".to_owned()],
        checks: Vec::new(),
    }
}

fn sample_recovery() -> RecoveryEvidence {
    RecoveryEvidence {
        tag: "forkctl/recovery/1".to_owned(),
        tag_object: "tagobj1".to_owned(),
        old_base: "base111".to_owned(),
        old_tip: "tip1111".to_owned(),
    }
}

fn sample_operation() -> OperationState {
    OperationState {
        schema: 2,
        id: "op-42".to_owned(),
        command: JournalCommand::Rebase,
        phase: "replay".to_owned(),
        started_at_unix_ms: 0,
        expected_remote_sha: "abc1234".to_owned(),
        old_base: "base111".to_owned(),
        old_tip: "tip1111".to_owned(),
        old_patches: Vec::new(),
        recovery: sample_recovery(),
        publication_recovery: None,
        intent: None,
        target: None,
        new_base: None,
        new_tip: None,
        report: None,
        next_actions: vec!["forkctl operation continue".to_owned()],
    }
}

fn render_result(result: &CommandResult) -> String {
    present_result(result).render(RenderOptions::new(ColorMode::Never).width(80))
}

#[test]
fn plan_response_renders_plan_notice() {
    let response = ApiResponse::success(
        "patch.list",
        ExecutionMode::Plan,
        Outcome::new(empty_patch_list()),
    );
    let rendered =
        present_response(&response, None).render(RenderOptions::new(ColorMode::Never).width(80));
    assert_snapshot!(rendered.trim_end_matches('\n'), @"
    forkctl · patch.list

    success · mutation plan ready; no state changed

    no patches
    ");
}

#[test]
fn success_response_renders_outcome_and_update_notices() {
    let outcome = Outcome {
        operation_id: None,
        result: empty_patch_list(),
        notices: vec![Notice {
            code: NoticeCode::NoChangesCaptured,
            message: "working tree clean".to_owned(),
            details: NoticeDetails::None,
        }],
    };
    let response = ApiResponse::success("patch.list", ExecutionMode::Execute, outcome);
    let rendered = present_response(&response, Some("forkctl 0.2.0 is available"))
        .render(RenderOptions::new(ColorMode::Never).width(80));
    assert_snapshot!(rendered.trim_end_matches('\n'), @"
    forkctl · patch.list

    no patches

    warning · NoChangesCaptured · working tree clean

    warning · forkctl 0.2.0 is available
    ");
}

#[rstest]
#[case::init(
    CommandResult::Init(InitResult {
        created: true,
        hydrated: false,
        manifest: "FORK.toml".to_owned(),
        base_target: BaseTarget {
            form: TargetForm::Tag,
            selector: "v1.0.0".to_owned(),
            commit: "base111".to_owned(),
            tag_object: None,
        },
        bookkeeping_commit: "book111".to_owned(),
        check: sample_check(),
    }),
    indoc! {"
            created  true
           hydrated  false
           manifest  FORK.toml
               base  base111
        bookkeeping  book111
    "}
)]
#[case::patch_create(
    CommandResult::PatchCreate(PatchCreateResult {
        active_patch: ActivePatchState::Draft {
            metadata: sample_patch(),
        },
    }),
    indoc! {"
        active patch  brand-theme
    "}
)]
#[case::patch_select(
    CommandResult::PatchSelect(PatchSelectResult {
        previous: Some(ActivePatchState::Existing {
            patch: "old-patch".to_owned(),
        }),
        active_patch: ActivePatchState::Existing {
            patch: "brand-theme".to_owned(),
        },
    }),
    indoc! {"
            previous  old-patch
        active patch  brand-theme
    "}
)]
#[case::patch_edit(
    CommandResult::PatchEdit(PatchEditResult {
        patch: sample_patch(),
        old_commit: "aaa1111".to_owned(),
        new_commit: "bbb2222".to_owned(),
        generated_paths: vec!["FORK.md".to_owned()],
        check: sample_check(),
    }),
    indoc! {"
             patch  brand-theme
        old commit  aaa1111
        new commit  bbb2222
         generated  FORK.md
    "}
)]
#[case::patch_refresh(
    CommandResult::PatchRefresh(PatchRefreshResult {
        patch: "brand-theme".to_owned(),
        capture: CaptureSource::Staged,
        captured_paths: vec!["src/theme.rs".to_owned()],
        old_commit: None,
        new_commit: "ccc3333".to_owned(),
        generated_paths: vec!["FORK.md".to_owned()],
        check: sample_check(),
    }),
    indoc! {"
             patch  brand-theme
          captured  src/theme.rs
        old commit  draft
        new commit  ccc3333
         generated  FORK.md
    "}
)]
#[case::patch_finish(
    CommandResult::PatchFinish(PatchFinishResult {
        patch: "brand-theme".to_owned(),
        check: sample_check(),
    }),
    indoc! {"
        patch  brand-theme
        check  passed
    "}
)]
#[case::patch_remove(
    CommandResult::PatchRemove(PatchTransitionResult {
        patch: "brand-theme".to_owned(),
        commit: "aaa1111".to_owned(),
        recovery_tag: "forkctl/recovery/1".to_owned(),
        new_tip: "ddd4444".to_owned(),
        check: sample_check(),
    }),
    indoc! {"
                patch  brand-theme
        former commit  aaa1111
              new tip  ddd4444
             recovery  forkctl/recovery/1
                check  passed
    "}
)]
#[case::contract_edit(
    CommandResult::ContractEdit(ContractEditResult {
        contracts: Contracts::new(vec!["docs/**".to_owned()], Vec::new()),
        generated_paths: Vec::new(),
        check: sample_check(),
    }),
    indoc! {"
              allowed base globs  1
        required text assertions  0
                           check  passed
    "}
)]
#[case::upgrade_current(
    CommandResult::Upgrade(UpgradeResult {
        from_schema: 2,
        to_schema: 2,
        generated_paths: Vec::new(),
        check: None,
    }),
    indoc! {"
        from schema  2
          to schema  2
           manifest  already current
    "}
)]
#[case::upgrade_migrated(
    CommandResult::Upgrade(UpgradeResult {
        from_schema: 1,
        to_schema: 2,
        generated_paths: vec!["FORK.md".to_owned()],
        check: Some(sample_check()),
    }),
    indoc! {"
        from schema  1
          to schema  2
          generated  FORK.md
              check  passed
    "}
)]
#[case::rebase(
    CommandResult::Rebase(Box::new(RebaseResult {
        selected_target: "v2.0.0".to_owned(),
        recovery: RebaseRecovery(sample_recovery()),
        new_base: "base222".to_owned(),
        new_tip: "tip2222".to_owned(),
        report_path: ".forkctl/report.md".to_owned(),
        report_object_id: "blob222".to_owned(),
        dropped_patches: vec!["merged-upstream".to_owned()],
        path_changed_patches: Vec::new(),
        check: sample_check(),
    })),
    indoc! {"
               target  v2.0.0
              old tip  tip1111
              new tip  tip2222
             recovery  forkctl/recovery/1
               report  .forkctl/report.md
              dropped  merged-upstream
        paths changed  none
    "}
)]
#[case::operation_continue_completed(
    CommandResult::OperationContinue(Box::new(OperationContinueResult {
        operation: None,
        result: None,
    })),
    indoc! {"
        operation  completed
    "}
)]
#[case::operation_continue_active(
    CommandResult::OperationContinue(Box::new(OperationContinueResult {
        operation: Some(sample_operation()),
        result: None,
    })),
    indoc! {"
        operation  op-42
    "}
)]
#[case::operation_abort(
    CommandResult::OperationAbort(OperationAbortResult {
        operation_id: "op-42".to_owned(),
        restored_tip: "tip1111".to_owned(),
        check: sample_check(),
    }),
    indoc! {"
           operation  op-42
        restored tip  tip1111
    "}
)]
#[case::plan_confirmed(
    CommandResult::Plan(MutationPlan {
        command: "rebase".to_owned(),
        reads: vec!["FORK.toml".to_owned()],
        writes: vec!["FORK.md".to_owned()],
        hooks: Vec::new(),
        ref_updates: vec!["refs/heads/main".to_owned()],
        paths: vec!["src/".to_owned()],
        requires_confirmation: true,
    }),
    indoc! {"
             command  rebase
               reads  FORK.toml
              writes  FORK.md
               hooks  none
         ref updates  refs/heads/main
               paths  src/
        confirmation  required
    "}
)]
#[case::plan_unconfirmed(
    CommandResult::Plan(MutationPlan {
        command: "patch.finish".to_owned(),
        reads: Vec::new(),
        writes: Vec::new(),
        hooks: Vec::new(),
        ref_updates: Vec::new(),
        paths: Vec::new(),
        requires_confirmation: false,
    }),
    indoc! {"
             command  patch.finish
               reads  none
              writes  none
               hooks  none
         ref updates  none
               paths  none
        confirmation  not required
    "}
)]
fn command_result_renders_expected_fields(#[case] result: CommandResult, #[case] expected: &str) {
    assert_eq!(render_result(&result), expected);
}
