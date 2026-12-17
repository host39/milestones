use crate::TaskTargetDto;
use crate::fields::{present, present_enum, rgb};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum FieldTypeDto {
    Text,
    Number,
    Date,
    SingleSelect,
    Iteration,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(format = "uuid")]
    pub project_id: String,
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    #[serde(rename = "type")]
    pub field_type: FieldTypeDto,
    #[schema(required, min_length = 1, max_length = 16)]
    pub unit: Option<String>,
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
pub struct CreateFieldRequest {
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    #[serde(rename = "type", deserialize_with = "present_enum::required")]
    #[cfg_attr(test, ts(as = "_"))]
    pub field_type: FieldTypeDto,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, min_length = 1, max_length = 16)]
    pub unit: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

#[derive(Debug, Default, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 1)]
pub struct PatchFieldRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, min_length = 1, max_length = 160)]
    pub title: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(min_length = 1, max_length = 16)]
    pub unit: Option<Option<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum FieldValueDto {
    #[schema(max_properties = 2)]
    Text {
        #[schema(max_length = 4096)]
        value: String,
    },
    #[schema(max_properties = 2)]
    Number { value: f64 },
    #[schema(max_properties = 2)]
    Date {
        #[schema(format=Date)]
        value: String,
    },
    #[schema(max_properties = 2)]
    Iteration {
        #[schema(format = "uuid")]
        value: String,
    },
    #[schema(max_properties = 2)]
    SingleSelect {
        #[schema(format = "uuid")]
        value: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldOptionDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(min_length = 1, max_length = 64)]
    pub name: String,
    #[schema(required, schema_with = rgb)]
    pub color: [u8; 3],
    #[schema(max_length = 256)]
    pub description: String,
}

/// Omit `id` to add a new option. Keep the returned ID when editing or reordering.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldOptionInput {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = "uuid")]
    pub id: Option<String>,
    #[schema(min_length = 1, max_length = 64)]
    pub name: String,
    #[schema(required, schema_with = rgb)]
    pub color: [u8; 3],
    #[schema(max_length = 256)]
    pub description: String,
}

/// Supply the full ordered list. Omitting an option used by a live task fails.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplaceFieldOptionsRequest {
    #[schema(max_items = 32)]
    pub options: Vec<FieldOptionInput>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldOptionsDto {
    #[schema(max_items = 32)]
    pub options: Vec<FieldOptionDto>,
}

/// A stored cycle with inclusive calendar dates and a stable ordinal within its field.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IterationDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(minimum = 1)]
    pub ordinal: i32,
    #[schema(format = Date)]
    pub first_date: String,
    #[schema(format = Date)]
    pub last_date: String,
    #[schema(minimum = 1, maximum = 366)]
    pub duration_days: i32,
    #[schema(required, min_length = 1, max_length = 64)]
    pub name: Option<String>,
}

/// Use null to restore the ordinal label. Completed iterations keep their duration.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateIterationRequest {
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required, min_length = 1, max_length = 64)]
    pub name: Option<String>,
    #[schema(minimum = 1, maximum = 366)]
    pub duration_days: i32,
}

#[derive(Clone, Copy, Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IterationCadenceDto {
    #[schema(minimum = 1, maximum = 366)]
    pub duration_days: i32,
    #[schema(minimum = 0, maximum = 365)]
    pub break_days: i32,
}

impl<'de> Deserialize<'de> for IterationCadenceDto {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Cadence {
            duration_days: i32,
            break_days: i32,
        }

        let Cadence {
            duration_days,
            break_days,
        } = crate::object::deserialize(deserializer)?;
        Ok(Self {
            duration_days,
            break_days,
        })
    }
}

/// A null schedule explicitly disables automatic generation.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(deny_unknown_fields)]
pub struct IterationScheduleDto {
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required)]
    pub schedule: Option<IterationCadenceDto>,
}

/// Append cycles after the last saved one. The first date is inclusive.
/// Break days between cycles default to zero.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppendIterationsRequest {
    #[schema(format = Date)]
    pub first_date: String,
    #[schema(minimum = 1, maximum = 366)]
    pub duration_days: i32,
    #[schema(minimum = 1, maximum = 52)]
    pub count: i32,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, minimum = 0, maximum = 365)]
    pub break_days: Option<i32>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IterationBatchDto {
    #[schema(min_items = 1, max_items = 52)]
    pub iterations: Vec<IterationDto>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldImpactDto {
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub task_count: u64,
    #[schema(required, max_items = 1024)]
    pub conversion_tasks: Option<Vec<TaskTargetDto>>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteFieldRequest {
    #[schema(minimum = 0, maximum = 9_007_199_254_740_991u64)]
    pub task_count: u64,
}

/// Convert only when the field ETag and all captured task revisions still match.
/// Include every live task with a value. Supply an empty list for an unpopulated field.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum ConvertFieldRequest {
    #[schema(max_properties = 2)]
    SingleSelect {
        #[schema(max_items = 1024)]
        tasks: Vec<TaskTargetDto>,
    },
}
