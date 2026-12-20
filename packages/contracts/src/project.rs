use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::ViewLayoutDto;
use crate::fields::{color, present, present_enum};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum ProjectStatusDto {
    Open,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(required, format = "uuid")]
    pub goal_id: Option<String>,
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    pub description: String,
    pub icon: String,
    #[schema(required, schema_with = color)]
    pub color: Option<[u8; 3]>,
    pub readme: String,
    #[schema(required, format = Date)]
    pub start: Option<String>,
    #[schema(required, format = Date)]
    pub end: Option<String>,
    pub archived: bool,
    pub status: ProjectStatusDto,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub revision: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[schema(format = DateTime)]
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedProjectDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    pub description: String,
    pub status: ProjectStatusDto,
    #[schema(required, format = Date)]
    pub start: Option<String>,
    #[schema(required, format = Date)]
    pub end: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectReaderDto {
    #[schema(format = "uuid")]
    pub id: String,
    pub read_tasks: bool,
    pub write_tasks: bool,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateProjectRequest {
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub initial_layout: Option<ViewLayoutDto>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(format = "uuid")]
    pub goal_id: Option<String>,
    pub title: String,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub icon: Option<String>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(schema_with = color)]
    pub color: Option<[u8; 3]>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub readme: Option<String>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(format = Date)]
    pub start: Option<String>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(format = Date)]
    pub end: Option<String>,
}

#[derive(Debug, Default, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 1)]
pub struct PatchProjectRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(format = "uuid")]
    pub goal_id: Option<Option<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub title: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub icon: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(schema_with = color)]
    pub color: Option<Option<[u8; 3]>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub readme: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(format = Date)]
    pub start: Option<Option<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(format = Date)]
    pub end: Option<Option<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub archived: Option<bool>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub status: Option<ProjectStatusDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_distinguish_omitted_cleared_and_set_fields() {
        let input = r#"{"goalId":null,"color":[1,2,3],"start":null,"status":"inProgress"}"#;
        let patch: PatchProjectRequest = serde_json::from_str(input).expect("project patch");
        assert_eq!(patch.goal_id, Some(None));
        assert_eq!(patch.color, Some(Some([1, 2, 3])));
        assert_eq!(patch.start, Some(None));
        assert_eq!(patch.end, None);
        assert_eq!(patch.status, Some(ProjectStatusDto::InProgress));
        assert_eq!(serde_json::to_string(&patch).expect("serialize"), input);
    }

    #[test]
    fn rejects_invalid_fields() {
        for body in [
            r#"{"goalId":null,"goalId":null}"#,
            r#"{"archived":null}"#,
            r#"{"status":null}"#,
            r#"{"status":"in_progress"}"#,
            r#"{"status":{"open":null}}"#,
            r#"{"readme":null}"#,
            r#"{"title":null}"#,
            r#"{"description":null}"#,
            r#"{"icon":null}"#,
            r#"{"ownerId":"x"}"#,
            r#"{"revision":"1"}"#,
            r#"{"color":[255,256,0]}"#,
        ] {
            assert!(
                serde_json::from_str::<PatchProjectRequest>(body).is_err(),
                "{body}"
            );
        }
    }
}
