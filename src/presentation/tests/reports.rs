use ctl_core::{ColorMode, Outcome as PresentOutcome, Present, RenderOptions};
use indoc::indoc;
use insta::assert_snapshot;
use rstest::rstest;
use serde_json::json;

use super::{render_result, sample_operation, sample_patch};
use crate::{
    manifest::{Patch, PublishMode, Trailer},
    presentation::{ErrorStream, Report},
    protocol::{
        ApiError, ApiErrorCode, ApiResponse, CommandResult, ErrorDetails, ExecutionMode,
        OperationStatusResult, PatchShowResult, PublishResult,
    },
};

#[rstest]
#[case::patch_show(
    CommandResult::PatchShow(PatchShowResult {
        patch: Patch {
            trailers: vec![Trailer {
                key: "Co-authored-by".to_owned(),
                text: "Dev <dev@example.test>".to_owned(),
            }],
            ..sample_patch()
        },
        commit: Some("eee5555".to_owned()),
        changed_paths: vec!["src/theme.rs".to_owned()],
        export: Some("patches/brand-theme.patch".to_owned()),
        active: true,
    }),
    indoc! {"
                  patch  brand-theme
                  layer  source
                purpose  downstream branding
        upstream status  local-only
              drop when  never
               trailers  Co-authored-by: Dev <dev@example.test>
                  scope  src/**
                 commit  eee5555
          changed paths  src/theme.rs
                 export  patches/brand-theme.patch
                 active  true
    "}
)]
#[case::publish_already_published(
    CommandResult::Publish(PublishResult {
        branch: "downstream".to_owned(),
        head: "abc1234".to_owned(),
        already_published: true,
        fast_forward: false,
        mode: PublishMode::Rewrite,
        recovery_tags: Vec::new(),
        pushed_refs: Vec::new(),
        expected_lease: "abc1234".to_owned(),
        proposal_branch: None,
        proposal_url: None,
    }),
    indoc! {"
             branch  downstream
               head  abc1234
               mode  rewrite
        publication  already published
           recovery  not required
              lease  abc1234
    "}
)]
#[case::publish_proposal(
    CommandResult::Publish(PublishResult {
        branch: "downstream".to_owned(),
        head: "def5678".to_owned(),
        already_published: false,
        fast_forward: false,
        mode: PublishMode::Propose,
        recovery_tags: vec!["forkctl/recovery/2".to_owned()],
        pushed_refs: Vec::new(),
        expected_lease: "abc1234".to_owned(),
        proposal_branch: Some("forkctl/proposal".to_owned()),
        proposal_url: Some("https://example.test/pr/9".to_owned()),
    }),
    indoc! {"
             branch  downstream
               head  def5678
               mode  propose
        publication  proposal https://example.test/pr/9
           recovery  forkctl/recovery/2
              lease  abc1234
    "}
)]
#[case::operation_status_active(
    CommandResult::OperationStatus(Box::new(OperationStatusResult {
        operation: Some(sample_operation()),
    })),
    indoc! {"
        operation
              id  op-42
         command  rebase
           phase  replay
        recovery  forkctl/recovery/1
            next  forkctl operation continue
    "}
)]
#[case::operation_status_none(
    CommandResult::OperationStatus(Box::new(OperationStatusResult { operation: None })),
    indoc! {"
        operation
        none
    "}
)]
fn detailed_command_results_render_expected_fields(
    #[case] result: CommandResult,
    #[case] expected: &str,
) {
    assert_eq!(render_result(&result), expected);
}

#[test]
fn report_variants_render_and_route_exit_codes() {
    let json_report = Report::json(json!({"ok": true}));
    assert_eq!(
        json_report
            .present()
            .render(RenderOptions::new(ColorMode::Never).width(80)),
        "{\"ok\":true}\n"
    );
    assert_eq!(json_report.outcome(), PresentOutcome::Success);
    assert_eq!(json_report.exit_code(), 0);

    let text_report = Report::text("plain text");
    assert_eq!(
        text_report
            .present()
            .render(RenderOptions::new(ColorMode::Never).width(80)),
        "plain text\n"
    );
    assert_eq!(text_report.outcome(), PresentOutcome::Success);
    assert_eq!(text_report.exit_code(), 0);

    let error_response = ApiResponse::error(
        "check",
        ExecutionMode::Execute,
        ApiError {
            code: ApiErrorCode::InvalidRequest,
            message: "bad argument".to_owned(),
            causes: vec!["missing patch name".to_owned()],
            details: ErrorDetails::None,
            retryable: false,
            suggested_command: Some("forkctl patch list".to_owned()),
        },
    );
    let stderr_error = Report::response(error_response.clone(), None, ErrorStream::Stderr);
    assert_eq!(stderr_error.outcome(), PresentOutcome::Error);
    assert_eq!(stderr_error.exit_code(), 2);
    assert_snapshot!(
        stderr_error
            .present()
            .render(RenderOptions::new(ColorMode::Never).width(80))
            .trim_end_matches('\n'),
        @"
    forkctl · check · error

    error · bad argument

         code  invalid_request
    caused by  missing patch name
         next  forkctl patch list
    "
    );

    let stdout_error = Report::response(error_response, None, ErrorStream::Stdout);
    assert_eq!(stdout_error.outcome(), PresentOutcome::Success);
    assert_eq!(stdout_error.exit_code(), 2);
}
