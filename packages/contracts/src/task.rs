use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::fields::{present, present_enum};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum PriorityDto {
    Low,
    Medium,
    High,
    Urgent,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum TaskStatusDto {
    Todo,
    InProgress,
    Done,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedTaskDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    pub status: TaskStatusDto,
    pub priority: PriorityDto,
    #[schema(required, format = Date)]
    pub start: Option<String>,
    #[schema(required, format = Date)]
    pub end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub assignee_name: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PatchSharedTaskRequest {
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub status: Option<TaskStatusDto>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub priority: Option<PriorityDto>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(format = "uuid")]
    pub project_id: String,
    #[schema(required, format = "uuid")]
    pub parent_task_id: Option<String>,
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    pub description: String,
    pub priority: PriorityDto,
    #[schema(format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: u32,
    #[schema(required, minimum = 0, maximum = 100_000)]
    pub estimate: Option<f64>,
    #[schema(required, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub tracked_minutes: Option<u32>,
    #[schema(required, format = Date)]
    pub start: Option<String>,
    // Inclusive due date.
    #[schema(required, format = Date)]
    pub end: Option<String>,
    pub status: TaskStatusDto,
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
pub struct CreateTaskRequest {
    pub title: String,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub priority: Option<PriorityDto>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub status: Option<TaskStatusDto>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(minimum = 0, maximum = 100_000)]
    pub estimate: Option<f64>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub tracked_minutes: Option<u32>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(format = Date)]
    pub start: Option<String>,
    #[cfg_attr(test, ts(optional = nullable))]
    #[schema(format = Date)]
    pub end: Option<String>,
}

#[derive(Debug, Default, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 1)]
pub struct PatchTaskRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub title: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub priority: Option<PriorityDto>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(minimum = 0, maximum = 100_000)]
    pub estimate: Option<Option<f64>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub tracked_minutes: Option<Option<u32>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(format = Date)]
    pub start: Option<Option<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(format = Date)]
    pub end: Option<Option<String>>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub status: Option<TaskStatusDto>,
}

#[derive(Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(deny_unknown_fields)]
pub struct TaskTargetDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub revision: String,
}

impl<'de> Deserialize<'de> for TaskTargetDto {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Target {
            id: String,
            revision: String,
        }

        let Target { id, revision } = crate::object::deserialize(deserializer)?;
        Ok(Self { id, revision })
    }
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 2)]
pub struct PatchTasksRequest {
    #[schema(min_items = 1, max_items = 50)]
    pub items: Vec<TaskTargetDto>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub status: Option<TaskStatusDto>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub priority: Option<PriorityDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_missing_cleared_and_zero_values() {
        let input = r#"{"estimate":null,"trackedMinutes":0,"start":null,"status":"inProgress"}"#;
        let patch: PatchTaskRequest = serde_json::from_str(input).expect("task patch");
        assert_eq!(patch.estimate, Some(None));
        assert_eq!(patch.tracked_minutes, Some(Some(0)));
        assert_eq!(patch.start, Some(None));
        assert_eq!(patch.end, None);
        assert_eq!(patch.status, Some(TaskStatusDto::InProgress));
        assert_eq!(serde_json::to_string(&patch).expect("serialize"), input);
    }

    #[test]
    fn rejects_duplicate_and_invalid_fields() {
        for input in [
            r#"{"estimate":null,"estimate":0}"#,
            r#"{"status":{"done":null}}"#,
            r#"{"priority":{"high":null}}"#,
            r#"{"parentTaskId":null}"#,
            r#"{"projectId":"other"}"#,
            r#"{"title":null}"#,
            r#"{"description":null}"#,
            r#"{"status":null}"#,
            r#"{"priority":null}"#,
            r#"{"order":null}"#,
            r#"{"trackedMinutes":4294967296}"#,
        ] {
            assert!(
                serde_json::from_str::<PatchTaskRequest>(input).is_err(),
                "{input}"
            );
        }
    }
}
