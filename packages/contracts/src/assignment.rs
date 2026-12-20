use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::ListResponse;

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskAssigneeDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(required)]
    pub display_name: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskAssignmentDto {
    #[schema(required)]
    pub assignee: Option<TaskAssigneeDto>,
    pub candidates: ListResponse<TaskAssigneeDto>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetTaskAssigneeRequest {
    #[schema(format = "uuid")]
    pub assignee_id: String,
}
