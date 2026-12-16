use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::fields::{present, rgb};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LabelDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(required, format = "uuid")]
    pub project_id: Option<String>,
    #[schema(min_length = 1)]
    pub name: String,
    #[schema(required, schema_with = rgb)]
    pub color: [u8; 3],
    pub description: String,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub revision: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[schema(format = DateTime)]
    pub updated_at: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateLabelRequest {
    // Omit or send null for a shared label. Scope cannot be changed later.
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(format = "uuid")]
    pub project_id: Option<String>,
    #[schema(min_length = 1)]
    pub name: String,
    #[schema(required, schema_with = rgb)]
    pub color: [u8; 3],
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
}

#[derive(Debug, Default, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 1)]
pub struct PatchLabelRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, min_length = 1)]
    pub name: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(schema_with = rgb)]
    pub color: Option<[u8; 3]>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssignLabelRequest {
    #[schema(format = "uuid")]
    pub label_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LabelAssignmentDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(format = "uuid")]
    pub label_id: String,
    #[schema(format = "uuid")]
    pub project_id: String,
    #[schema(format = "uuid")]
    pub task_id: String,
    #[schema(required, format = "uuid")]
    pub subtask_id: Option<String>,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub revision: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[schema(format = DateTime)]
    pub updated_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_has_only_mutable_non_null_fields() {
        for body in [
            r#"{"projectId":null}"#,
            r#"{"name":"one","name":"two"}"#,
            r#"{"name":null}"#,
            r#"{"color":null}"#,
            r#"{"color":[0,255,256]}"#,
            r#"{"description":null}"#,
        ] {
            assert!(
                serde_json::from_str::<PatchLabelRequest>(body).is_err(),
                "{body}"
            );
        }
        let body = r#"{"color":[0,1,255]}"#;
        let patch: PatchLabelRequest = serde_json::from_str(body).expect("valid color");
        assert_eq!(serde_json::to_string(&patch).expect("serialize"), body);
    }
}
