use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::TaskStatusDto;
use crate::fields::{present, present_enum};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum ViewLayoutDto {
    Table,
    Board,
    Roadmap,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ViewDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(format = "uuid")]
    pub project_id: String,
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    pub layout: ViewLayoutDto,
    /// Default task filter. An empty string shows all tasks.
    #[schema(max_length = 2048)]
    pub filter: String,
    #[schema(format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: u32,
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
pub struct CreateViewRequest {
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    #[serde(deserialize_with = "present_enum::required")]
    #[cfg_attr(test, ts(as = "_"))]
    pub layout: ViewLayoutDto,
    /// Omit to show all tasks.
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_length = 2048)]
    pub filter: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

#[derive(Debug, Default, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 1)]
pub struct PatchViewRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, min_length = 1, max_length = 160)]
    pub title: Option<String>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub layout: Option<ViewLayoutDto>,
    /// Omit to preserve the filter or send an empty string to clear it.
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_length = 2048)]
    pub filter: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

/// Supply both neighbors in the destination after removing the moving task.
/// Null marks an edge. Omitted status keeps the task in its current lane.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveTaskRequest {
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub task_revision: String,
    #[serde(deserialize_with = "Option::deserialize")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(required, format = "uuid")]
    pub previous_id: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(required, format = "uuid")]
    pub next_id: Option<String>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_", optional))]
    #[schema(nullable = false)]
    pub status: Option<TaskStatusDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_require_explicit_boundaries_and_never_accept_ranks() {
        let valid = r#"{"taskRevision":"1","previousId":null,"nextId":null}"#;
        assert!(serde_json::from_str::<MoveTaskRequest>(valid).is_ok());
        for body in [
            r#"{"taskRevision":"1","nextId":null}"#,
            r#"{"taskRevision":"1","previousId":null}"#,
            r#"{"taskRevision":1,"previousId":null,"nextId":null}"#,
            r#"{"taskRevision":"1","previousId":null,"nextId":null,"status":null}"#,
            r#"{"taskRevision":"1","previousId":null,"nextId":null,"status":{"done":null}}"#,
            r#"{"taskRevision":"1","previousId":null,"nextId":null,"rank":1}"#,
        ] {
            assert!(serde_json::from_str::<MoveTaskRequest>(body).is_err());
        }
    }

    #[test]
    fn filter_distinguishes_absence_and_clear() {
        let create =
            serde_json::from_str::<CreateViewRequest>(r#"{"title":"Open","layout":"table"}"#)
                .expect("filter is optional");
        assert_eq!(create.filter, None);
        let patch =
            serde_json::from_str::<PatchViewRequest>(r#"{"filter":""}"#).expect("clear a filter");
        assert_eq!(patch.filter.as_deref(), Some(""));
        for value in ["null", "1", "[]", r#""a","filter":"b""#] {
            let body = format!(r#"{{"title":"Plan","layout":"board","filter":{value}}}"#);
            assert!(serde_json::from_str::<CreateViewRequest>(&body).is_err());
            assert!(serde_json::from_str::<PatchViewRequest>(&body).is_err());
        }
    }

    #[test]
    fn only_known_layout_strings_and_fields_are_accepted() {
        for value in ["null", "0", r#""Board""#, r#"{"table":null}"#] {
            let body = format!(r#"{{"title":"Plan","layout":{value}}}"#);
            assert!(serde_json::from_str::<CreateViewRequest>(&body).is_err());
            assert!(serde_json::from_str::<PatchViewRequest>(&body).is_err());
        }
        for body in [
            r#"{"id":"x"}"#,
            r#"{"ownerId":"x"}"#,
            r#"{"revision":"1"}"#,
            r#"{"order":-1}"#,
            r#"{"order":4294967296}"#,
            r#"{"order":null}"#,
            r#"{"title":null}"#,
            r#"{"title":"one","title":"two"}"#,
        ] {
            assert!(serde_json::from_str::<PatchViewRequest>(body).is_err());
        }
    }
}
