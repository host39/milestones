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

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FieldOptionInput {
    /// Omit to add a new option. Retain the returned ID when editing or reordering.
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

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplaceFieldOptionsRequest {
    /// Supply the full ordered list. Omitting an option used by a live task fails.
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
