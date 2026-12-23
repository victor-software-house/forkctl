use clap::ValueEnum;

use super::{ActivePatchState, ApiInvocation, ApiResponse, OperationState, PROTOCOL_VERSION};
use crate::manifest::Manifest;

#[derive(Debug, Clone, Copy, Eq, PartialEq, ValueEnum)]
pub(crate) enum SchemaDocument {
    Bundle,
    Manifest,
    Invocation,
    Response,
    ActiveState,
    Operation,
}

pub(crate) fn schema_document(document: SchemaDocument) -> serde_json::Result<serde_json::Value> {
    match document {
        SchemaDocument::Bundle => Ok(serde_json::json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "forkctl_protocol_version": PROTOCOL_VERSION,
            "schemas": {
                "manifest": schemars::schema_for!(Manifest),
                "invocation": schemars::schema_for!(ApiInvocation),
                "response": schemars::schema_for!(ApiResponse),
                "active_state": schemars::schema_for!(ActivePatchState),
                "operation": schemars::schema_for!(OperationState),
            }
        })),
        SchemaDocument::Manifest => serde_json::to_value(schemars::schema_for!(Manifest)),
        SchemaDocument::Invocation => serde_json::to_value(schemars::schema_for!(ApiInvocation)),
        SchemaDocument::Response => serde_json::to_value(schemars::schema_for!(ApiResponse)),
        SchemaDocument::ActiveState => {
            serde_json::to_value(schemars::schema_for!(ActivePatchState))
        }
        SchemaDocument::Operation => serde_json::to_value(schemars::schema_for!(OperationState)),
    }
}
