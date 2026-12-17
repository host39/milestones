use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Resolve each endpoint through its complete hierarchy on every write.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DependencyPath {
    // The OpenAPI generator does not propagate deny_unknown_fields to variants.
    #[schema(max_properties = 2)]
    #[serde(rename_all = "camelCase")]
    Project {
        #[schema(format = "uuid")]
        project_id: String,
    },
    #[schema(max_properties = 3)]
    #[serde(rename_all = "camelCase")]
    Task {
        #[schema(format = "uuid")]
        project_id: String,
        #[schema(format = "uuid")]
        task_id: String,
    },
    #[schema(max_properties = 4)]
    #[serde(rename_all = "camelCase")]
    Subtask {
        #[schema(format = "uuid")]
        project_id: String,
        #[schema(format = "uuid")]
        task_id: String,
        #[schema(format = "uuid")]
        subtask_id: String,
    },
}

/// Creating or redirecting an edge always requires both endpoints together.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyRequest {
    #[serde(with = "crate::object")]
    #[cfg_attr(test, ts(as = "_"))]
    pub blocker: DependencyPath,
    #[serde(with = "crate::object")]
    #[cfg_attr(test, ts(as = "_"))]
    pub blocked: DependencyPath,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum DependencyKind {
    Project,
    Task,
    Subtask,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyEndpoint {
    pub kind: DependencyKind,
    #[schema(format = "uuid")]
    pub id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyDto {
    #[schema(format = "uuid")]
    pub id: String,
    pub blocker: DependencyEndpoint,
    pub blocked: DependencyEndpoint,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub revision: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[schema(format = DateTime)]
    pub updated_at: String,
}

/// A direct dependency whose scheduled start precedes the prerequisite's finish.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyScheduleWarningDto {
    pub dependency: DependencyDto,
    #[schema(format = Date)]
    pub blocker_finish: String,
    #[schema(format = Date)]
    pub blocked_start: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_reject_duplicate_fields_and_ambiguous_kinds() {
        for path in [
            r#"{"kind":"task","projectId":"a","taskId":"b","taskId":"c"}"#,
            r#"{"kind":"project","kind":"task","projectId":"a","taskId":"b"}"#,
            r#"{"kind":"project","projectId":"a","taskId":"b"}"#,
            r#"{"kind":"subtask","projectId":"a","subtaskId":"c"}"#,
            r#"{"kind":"goal","goalId":"a"}"#,
            r#"{"kind":0,"projectId":"a"}"#,
            r#"{"kind":{"project":null},"projectId":"a"}"#,
            r#"["project","a"]"#,
        ] {
            let body =
                format!(r#"{{"blocker":{path},"blocked":{{"kind":"project","projectId":"b"}}}}"#);
            assert!(
                serde_json::from_str::<DependencyRequest>(&body).is_err(),
                "{body}"
            );
        }
    }
}
