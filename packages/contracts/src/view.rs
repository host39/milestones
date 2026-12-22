use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use utoipa::ToSchema;

use crate::fields::{present, present_enum};
use crate::{FieldDto, FieldOptionDto, TaskDto, TaskStatusDto};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum ViewLayoutDto {
    Table,
    Board,
    Roadmap,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum BoardSwimlaneDto {
    None,
    Priority,
    Assignee,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum TableGroupingDto {
    None,
    Status,
    Priority,
    Assignee,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum TaskSortFieldDto {
    Title,
    Status,
    Priority,
    Start,
    Due,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub enum SortDirectionDto {
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(deny_unknown_fields)]
pub struct TaskSortDto {
    pub field: TaskSortFieldDto,
    pub direction: SortDirectionDto,
}

impl<'de> Deserialize<'de> for TaskSortDto {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Level {
            #[serde(deserialize_with = "present_enum::required")]
            field: TaskSortFieldDto,
            #[serde(deserialize_with = "present_enum::required")]
            direction: SortDirectionDto,
        }

        let Level { field, direction } = crate::object::deserialize(deserializer)?;
        Ok(Self { field, direction })
    }
}

/// visibleFieldIds lists unique UUIDv7 IDs in canonical ID order. Roadmaps show none.
/// tableColumns orders Table columns and lists the shown built-in columns. A nonempty list includes title.
/// Custom columns are shown through visibleFieldIds. Visible custom fields omitted from tableColumns follow project field order.
/// An empty tableColumns list shows all built-in columns and uses the default order.
/// Board columns use Status when boardColumnFieldId is null.
/// Roadmap uses the built-in start and end for null roadmapStartFieldId and roadmapEndFieldId.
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
    #[schema(max_items = 100)]
    pub visible_field_ids: Vec<String>,
    #[schema(required, format = "uuid")]
    pub board_column_field_id: Option<String>,
    pub board_swimlane: BoardSwimlaneDto,
    pub table_grouping: TableGroupingDto,
    // Per-column widths in CSS pixels. Empty means default widths.
    pub table_column_widths: BTreeMap<String, u16>,
    // Ordered Table column keys. Empty uses the default columns and order.
    #[schema(max_items = 104)]
    pub table_columns: Vec<String>,
    #[schema(required, format = "uuid")]
    pub roadmap_start_field_id: Option<String>,
    #[schema(required, format = "uuid")]
    pub roadmap_end_field_id: Option<String>,
    #[schema(max_length = 2048)]
    pub filter: String,
    // Distinct sort fields in precedence order. Empty means manual order.
    #[schema(max_items = 2)]
    pub sort: Vec<TaskSortDto>,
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
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_length = 2048)]
    pub filter: Option<String>,
    // Omit or send an empty array for manual order.
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_items = 2)]
    pub sort: Option<Vec<TaskSortDto>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

/// Set visibleFieldIds for a Table or Board. Omit to preserve, [] to clear. Moving to a Roadmap clears it.
/// Set tableColumns for Table column order and built-in visibility. Omit to keep it or send [] for defaults.
/// Moving away from Table clears tableColumns. Set visibleFieldIds separately for custom column visibility.
/// On a Board, select a single-select or iteration field with boardColumnFieldId.
/// Omit it to keep the selection or send null to use Status. Changing layout away from Board clears it.
/// Use boardSwimlane to group a Board by priority or assignee, or select none. Leaving Board clears grouping.
/// On a Roadmap, select Date fields with roadmapStartFieldId and roadmapEndFieldId.
/// Omit either to keep it or send null to use its built-in date. Leaving Roadmap clears both.
#[derive(Debug, Default, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 1)]
pub struct PatchViewRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_items = 100)]
    pub visible_field_ids: Option<Vec<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_", optional = nullable))]
    #[schema(format = "uuid")]
    pub board_column_field_id: Option<Option<String>>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub board_swimlane: Option<BoardSwimlaneDto>,
    #[serde(
        default,
        with = "present_enum",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub table_grouping: Option<TableGroupingDto>,
    // Replace the saved widths. An empty object restores the default widths.
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub table_column_widths: Option<BTreeMap<String, u16>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_items = 104)]
    pub table_columns: Option<Vec<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_", optional = nullable))]
    #[schema(format = "uuid")]
    pub roadmap_start_field_id: Option<Option<String>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_", optional = nullable))]
    #[schema(format = "uuid")]
    pub roadmap_end_field_id: Option<Option<String>>,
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
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_length = 2048)]
    pub filter: Option<String>,
    // Omit to preserve sorting or send an empty array for manual order.
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, max_items = 2)]
    pub sort: Option<Vec<TaskSortDto>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

/// Display values in the same order as the fields. Null means unassigned.
/// Text previews truncate after 160 Unicode scalars, with an ellipsis.
/// Numbers omit units, dates use YYYY-MM-DD, options and iterations use their labels.
#[derive(Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct TaskValuesDto {
    #[schema(format = "uuid")]
    pub task_id: String,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub task_revision: String,
    #[schema(max_items = 100)]
    pub values: Vec<Option<String>>,
}

/// boardFieldRevision tracks the custom Board source even if hidden on cards.
/// Visible fields in project order and up to 400 display values in one snapshot.
#[derive(Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct ViewValuesDto {
    #[schema(required, pattern = "^[1-9][0-9]{0,18}$")]
    pub board_field_revision: Option<String>,
    #[schema(min_items = 1, max_items = 100)]
    pub fields: Vec<FieldDto>,
    #[schema(max_items = 50)]
    pub items: Vec<TaskValuesDto>,
}

/// Both dates are required. Explicit null clears the corresponding Roadmap source.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoadmapDatesDto {
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub task_revision: String,
    #[serde(deserialize_with = "Option::deserialize")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(required, format = Date)]
    pub start: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(required, format = Date)]
    pub end: Option<String>,
}

/// A task and its effective dates in the selected Roadmap.
#[derive(Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct RoadmapTaskDto {
    pub task: TaskDto,
    #[schema(required, format = Date)]
    pub start: Option<String>,
    #[schema(required, format = Date)]
    pub end: Option<String>,
}

/// A task and its live column ID. Null places the task in No Value.
#[derive(Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct BoardTaskDto {
    pub task: TaskDto,
    #[schema(required, format = "uuid")]
    pub column_id: Option<String>,
}

/// The selected custom field type. Iteration metadata is listed separately by field.
#[derive(Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BoardSourceDto {
    SingleSelect {
        #[schema(max_items = 32)]
        options: Vec<FieldOptionDto>,
    },
    Iteration,
}

/// The column source and one filtered page of assignments for a custom Board.
#[derive(Debug, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase")]
pub struct BoardTasksDto {
    #[schema(format = "uuid")]
    pub field_id: String,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub field_revision: String,
    pub source: BoardSourceDto,
    pub items: Vec<BoardTaskDto>,
    #[cfg_attr(test, ts(type = "number"))]
    pub total: u64,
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

/// An active option or a retained iteration in the Board's selected field.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum BoardColumnValueDto {
    #[schema(max_properties = 2)]
    SingleSelect {
        #[schema(format = "uuid")]
        value: String,
    },
    #[schema(max_properties = 2)]
    Iteration {
        #[schema(format = "uuid")]
        value: String,
    },
}

/// Move a task to the named field's column. Null value means unassigned.
/// Both neighbor IDs are required; null marks the start or end of the destination column.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveBoardTaskRequest {
    #[schema(format = "uuid")]
    pub field_id: String,
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub field_revision: String,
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
    #[serde(deserialize_with = "Option::deserialize")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(required)]
    pub value: Option<BoardColumnValueDto>,
}

/// A lane in a default Status Board or in its selected custom field.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WipLaneDto {
    #[schema(max_properties = 2)]
    Status { status: crate::TaskStatusDto },
    #[schema(max_properties = 2)]
    SingleSelect {
        #[schema(format = "uuid")]
        id: String,
    },
    #[schema(max_properties = 2)]
    Iteration {
        #[schema(format = "uuid")]
        id: String,
    },
    #[schema(max_properties = 1)]
    Unassigned {},
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WipLimitDto {
    #[serde(with = "crate::object")]
    #[cfg_attr(test, ts(as = "_"))]
    pub lane: WipLaneDto,
    #[schema(maximum = 100_000)]
    pub max_items: u32,
}

/// Replace configured column limits. Omitted lanes are uncapped.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(deny_unknown_fields)]
pub struct ReplaceWipLimitsRequest {
    #[schema(max_items = 100)]
    pub limits: Vec<WipLimitDto>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WipStatusDto {
    pub lane: WipLaneDto,
    pub max_items: u32,
    pub count: u64,
    pub warning: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_swimlane_patch_accepts_only_known_strings() {
        let absent = serde_json::from_str::<PatchViewRequest>("{}").expect("optional grouping");
        assert_eq!(absent.board_swimlane, None);
        for (body, grouping) in [
            (r#"{"boardSwimlane":"none"}"#, BoardSwimlaneDto::None),
            (
                r#"{"boardSwimlane":"priority"}"#,
                BoardSwimlaneDto::Priority,
            ),
        ] {
            let patch = serde_json::from_str::<PatchViewRequest>(body).expect("valid grouping");
            assert_eq!(patch.board_swimlane, Some(grouping));
            assert_eq!(
                serde_json::to_string(&patch).expect("serialize grouping"),
                body
            );
        }
        for body in [
            r#"{"boardSwimlane":null}"#,
            r#"{"boardSwimlane":"status"}"#,
            r#"{"boardSwimlane":{"priority":null}}"#,
        ] {
            assert!(serde_json::from_str::<PatchViewRequest>(body).is_err());
        }
    }

    #[test]
    fn unassigned_wip_lane_requires_only_its_kind() {
        let body = r#"{"lane":{"kind":"unassigned"},"maxItems":2}"#;
        let limit = serde_json::from_str::<WipLimitDto>(body).expect("unassigned lane");
        assert_eq!(limit.lane, WipLaneDto::Unassigned {});
        assert_eq!(serde_json::to_string(&limit).expect("serialize lane"), body);
        let unknown_property = r#"{"lane":{"kind":"unassigned","id":"extra"},"maxItems":2}"#;
        assert!(serde_json::from_str::<WipLimitDto>(unknown_property).is_err());
    }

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
    fn sort_requires_an_array_of_strict_objects() {
        let patch = serde_json::from_str::<PatchViewRequest>(r#"{"sort":[]}"#).expect("manual");
        assert_eq!(patch.sort, Some(vec![]));
        for value in [
            "null",
            "{}",
            "[null]",
            r#"[["title","asc"]]"#,
            r#"[{"field":"due"}]"#,
            r#"[{"field":"unknown","direction":"desc"}]"#,
            r#"[{"field":"title","direction":"ASC"}]"#,
            r#"[{"field":{"title":null},"direction":"asc"}]"#,
            r#"[{"field":"title","direction":{"desc":null}}]"#,
            r#"[{"field":"title","direction":"asc","key":1}]"#,
            r#"[{"field":"title","field":"due","direction":"asc"}]"#,
        ] {
            let body = format!(r#"{{"title":"Plan","layout":"board","sort":{value}}}"#);
            assert!(
                serde_json::from_str::<CreateViewRequest>(&body).is_err(),
                "{value}"
            );
            assert!(
                serde_json::from_str::<PatchViewRequest>(&body).is_err(),
                "{value}"
            );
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
