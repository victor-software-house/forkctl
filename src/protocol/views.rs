use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Serialize, Serializer, ser::SerializeStruct};
use serde_json::{Map, Value};

use crate::{
    manifest::{Base, Downstream, PublishMode, RecoveryEvidence, Upstream},
    state::OperationState,
};

#[derive(Debug, Clone)]
pub(crate) struct OperationErrorDetails(pub OperationState);

impl Serialize for OperationErrorDetails {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("OperationErrorDetails", 4)?;
        state.serialize_field("operation_id", &self.0.id)?;
        state.serialize_field("command", &format!("{:?}", self.0.command).to_lowercase())?;
        state.serialize_field("phase", &self.0.phase)?;
        state.serialize_field("next_actions", &self.0.next_actions)?;
        state.end()
    }
}

impl JsonSchema for OperationErrorDetails {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "OperationErrorDetails".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        object_schema([
            ("operation_id", generator.subschema_for::<String>()),
            ("command", generator.subschema_for::<String>()),
            ("phase", generator.subschema_for::<String>()),
            ("next_actions", generator.subschema_for::<Vec<String>>()),
        ])
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DownstreamStatus(pub Downstream);

impl Serialize for DownstreamStatus {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("DownstreamStatus", 3)?;
        state.serialize_field("declared_branch", &self.0.branch)?;
        state.serialize_field("publish_mode", &self.0.publish)?;
        state.serialize_field("downstream_remote", &self.0.remote)?;
        state.end()
    }
}

impl JsonSchema for DownstreamStatus {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "DownstreamStatus".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        object_schema([
            ("declared_branch", generator.subschema_for::<String>()),
            ("publish_mode", generator.subschema_for::<PublishMode>()),
            ("downstream_remote", generator.subschema_for::<String>()),
        ])
    }
}

#[derive(Debug, Clone)]
pub(crate) struct UpstreamStatus(pub Upstream);

impl Serialize for UpstreamStatus {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("UpstreamStatus", 2)?;
        state.serialize_field("upstream_remote", &self.0.remote)?;
        state.serialize_field("upstream_fetch_ref", &self.0.fetch_ref)?;
        state.end()
    }
}

impl JsonSchema for UpstreamStatus {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "UpstreamStatus".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        object_schema([
            ("upstream_remote", generator.subschema_for::<String>()),
            ("upstream_fetch_ref", generator.subschema_for::<String>()),
        ])
    }
}

#[derive(Debug, Clone)]
pub(crate) struct BaseStatus(pub Base);

impl Serialize for BaseStatus {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("BaseStatus", 3)?;
        state.serialize_field("selected_target", &self.0.target.selector)?;
        state.serialize_field("canonical_base", &self.0.canonical)?;
        state.serialize_field("stack_base", &self.0.stack)?;
        state.end()
    }
}

impl JsonSchema for BaseStatus {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "BaseStatus".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        object_schema([
            ("selected_target", generator.subschema_for::<String>()),
            ("canonical_base", generator.subschema_for::<String>()),
            ("stack_base", generator.subschema_for::<String>()),
        ])
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RebaseRecovery(pub RecoveryEvidence);

impl Serialize for RebaseRecovery {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("RebaseRecovery", 4)?;
        state.serialize_field("old_base", &self.0.old_base)?;
        state.serialize_field("old_tip", &self.0.old_tip)?;
        state.serialize_field("recovery_tag", &self.0.tag)?;
        state.serialize_field("recovery_tag_object", &self.0.tag_object)?;
        state.end()
    }
}

impl JsonSchema for RebaseRecovery {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "RebaseRecovery".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        object_schema([
            ("old_base", generator.subschema_for::<String>()),
            ("old_tip", generator.subschema_for::<String>()),
            ("recovery_tag", generator.subschema_for::<String>()),
            ("recovery_tag_object", generator.subschema_for::<String>()),
        ])
    }
}

fn object_schema<const N: usize>(properties: [(&str, Schema); N]) -> Schema {
    let mut prop_map = Map::new();
    let mut required = Vec::new();
    for (name, schema) in properties {
        required.push(Value::String(name.to_owned()));
        prop_map.insert(name.to_owned(), schema.to_value());
    }
    Map::from_iter([
        ("type".to_owned(), Value::String("object".to_owned())),
        ("properties".to_owned(), Value::Object(prop_map)),
        ("required".to_owned(), Value::Array(required)),
    ])
    .into()
}
