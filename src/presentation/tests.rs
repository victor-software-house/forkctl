use ctl_core::{ColorMode, RenderOptions};
use insta::assert_snapshot;

use super::present_response;
use crate::protocol::{
    ApiResponse, CommandResult, ExecutionMode, Notice, NoticeCode, NoticeDetails, Outcome,
    PatchListResult,
};

fn empty_patch_list() -> CommandResult {
    CommandResult::PatchList(PatchListResult {
        patches: Vec::new(),
        active_patch: None,
    })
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
