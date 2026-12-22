use std::collections::BTreeMap;

use milestones_core::{
    BoardSwimlane, DomainError, DomainResult, ProjectView, SortDirection, TableGrouping, TaskSort,
    TaskSortField, ViewLayout, ViewSort,
};
use uuid::Uuid;

use crate::repositories::record::HeaderRow;

#[derive(sqlx::FromRow)]
pub(crate) struct ViewRow {
    #[sqlx(flatten)]
    header: HeaderRow,
    project_id: Uuid,
    title: String,
    layout: String,
    board_column_field_id: Option<Uuid>,
    visible_ids: Option<String>,
    board_swimlane: String,
    table_grouping: String,
    table_column_widths: sqlx::types::Json<BTreeMap<String, u16>>,
    table_columns: Vec<String>,
    roadmap_start_field_id: Option<Uuid>,
    roadmap_end_field_id: Option<Uuid>,
    task_filter: String,
    #[sqlx(flatten)]
    sort: SortRow,
    sort_order: i64,
}

#[derive(sqlx::FromRow)]
pub(super) struct SortRow {
    sort_field: Option<String>,
    sort_direction: Option<String>,
    then_field: Option<String>,
    then_direction: Option<String>,
}

pub(crate) fn field(level: &TaskSort) -> &'static str {
    match level.field {
        TaskSortField::Title => "title",
        TaskSortField::Status => "status",
        TaskSortField::Priority => "priority",
        TaskSortField::Start => "start",
        TaskSortField::Due => "due",
    }
}

pub(crate) fn direction(level: &TaskSort) -> &'static str {
    match level.direction {
        SortDirection::Asc => "asc",
        SortDirection::Desc => "desc",
    }
}

impl TryFrom<SortRow> for ViewSort {
    type Error = DomainError;

    fn try_from(row: SortRow) -> DomainResult<Self> {
        let mut levels = Vec::new();
        for (index, (field, direction)) in [
            (row.sort_field, row.sort_direction),
            (row.then_field, row.then_direction),
        ]
        .into_iter()
        .enumerate()
        {
            if field.is_none() && direction.is_none() {
                continue;
            }
            if index != levels.len() {
                return Err(invalid("missing primary sort field"));
            }
            let field = match field.as_deref() {
                Some("title") => TaskSortField::Title,
                Some("status") => TaskSortField::Status,
                Some("priority") => TaskSortField::Priority,
                Some("start") => TaskSortField::Start,
                Some("due") => TaskSortField::Due,
                _ => return Err(invalid("sort field")),
            };
            let direction = match direction.as_deref() {
                Some("asc") => SortDirection::Asc,
                Some("desc") => SortDirection::Desc,
                _ => return Err(invalid("sort direction")),
            };
            levels.push(TaskSort { field, direction });
        }
        ViewSort::new(levels).map_err(invalid)
    }
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.views.row.invalid", error)
}

pub(crate) fn layout(value: ViewLayout) -> &'static str {
    match value {
        ViewLayout::Table => "table",
        ViewLayout::Board => "board",
        ViewLayout::Roadmap => "roadmap",
    }
}

pub(crate) fn order(value: i64) -> DomainResult<u32> {
    u32::try_from(value).map_err(invalid)
}

pub(crate) fn swimlane(value: BoardSwimlane) -> &'static str {
    match value {
        BoardSwimlane::None => "none",
        BoardSwimlane::Priority => "priority",
        BoardSwimlane::Assignee => "assignee",
    }
}

impl TryFrom<ViewRow> for ProjectView {
    type Error = DomainError;

    fn try_from(row: ViewRow) -> DomainResult<Self> {
        let layout = match row.layout.as_str() {
            "table" => ViewLayout::Table,
            "board" => ViewLayout::Board,
            "roadmap" => ViewLayout::Roadmap,
            _ => return Err(invalid("layout")),
        };
        let grouping = match row.board_swimlane.as_str() {
            "none" => BoardSwimlane::None,
            "priority" => BoardSwimlane::Priority,
            "assignee" => BoardSwimlane::Assignee,
            _ => return Err(invalid("board swimlane")),
        };
        let table =
            TableGrouping::parse(&row.table_grouping).ok_or_else(|| invalid("table grouping"))?;
        let visible = row
            .visible_ids
            .iter()
            .flat_map(|ids| ids.split(','))
            .map(Uuid::try_parse)
            .collect::<Result<Vec<_>, _>>()
            .map_err(invalid)?;
        Self::restore(
            row.header.record()?,
            row.project_id,
            &row.title,
            layout,
            &row.task_filter,
            ViewSort::try_from(row.sort)?,
            order(row.sort_order)?,
        )
        .and_then(|view| view.restore_visible_fields(visible))
        .and_then(|view| view.restore_board_column(row.board_column_field_id))
        .and_then(|view| view.restore_board_swimlane(grouping))
        .and_then(|view| view.restore_table_grouping(table))
        .and_then(|view| view.restore_table_column_widths(row.table_column_widths.0))
        .and_then(|view| view.restore_table_columns(row.table_columns))
        .and_then(|view| {
            view.restore_roadmap_dates(row.roadmap_start_field_id, row.roadmap_end_field_id)
        })
        .map_err(invalid)
    }
}
