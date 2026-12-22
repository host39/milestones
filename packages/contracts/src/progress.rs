use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCountsDto {
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub open: u64,
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub in_progress: u64,
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub completed: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgressDto {
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub done: u64,
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub total: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectProgressDto {
    #[schema(format = "uuid")]
    pub id: String,
    pub progress: ProgressDto,
    /// Open top-level tasks due before today in UTC.
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub overdue: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WeightedProgressDto {
    #[schema(minimum = 0)]
    pub done_points: f64,
    #[schema(exclusive_minimum = 0)]
    pub total_points: f64,
    #[schema(minimum = 0, maximum = 1)]
    pub fraction: f64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectProgressSampleDto {
    #[schema(format = Date)]
    pub day: String,
    pub progress: ProgressDto,
}
