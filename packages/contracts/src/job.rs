use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobDto {
    pub name: String,
    pub cadence_seconds: i32,
    pub next_run_at: String,
    pub last_started_at: Option<String>,
    /// Null before the first completion or while an attempt is unfinished.
    pub last_finished_at: Option<String>,
    pub failures: i32,
    pub last_error: Option<String>,
}
