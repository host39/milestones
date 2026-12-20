use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{IterationDto, PriorityDto, TaskStatusDto};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NumberStatsDto {
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub task_count: u64,
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub value_count: u64,
    pub sum: f64,
    #[schema(required)]
    pub average: Option<f64>,
    #[schema(required)]
    pub min: Option<f64>,
    #[schema(required)]
    pub max: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum AggregateGroupDto {
    Status {
        status: TaskStatusDto,
        stats: NumberStatsDto,
    },
    Priority {
        priority: PriorityDto,
        stats: NumberStatsDto,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ViewAggregatesDto {
    pub overall: NumberStatsDto,
    #[schema(max_items = 4)]
    pub groups: Vec<AggregateGroupDto>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IterationProgressDto {
    #[schema(format = "uuid")]
    pub field_id: String,
    pub field_title: String,
    pub iteration: IterationDto,
    pub planned: u64,
    pub done: u64,
}
