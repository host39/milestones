use milestones_core::{DomainError, DomainResult, ProjectView, ViewLayout};
use uuid::Uuid;

use crate::repositories::record::HeaderRow;

#[derive(sqlx::FromRow)]
pub(crate) struct ViewRow {
    #[sqlx(flatten)]
    header: HeaderRow,
    project_id: Uuid,
    title: String,
    layout: String,
    task_filter: String,
    sort_order: i64,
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

impl TryFrom<ViewRow> for ProjectView {
    type Error = DomainError;

    fn try_from(row: ViewRow) -> DomainResult<Self> {
        let layout = match row.layout.as_str() {
            "table" => ViewLayout::Table,
            "board" => ViewLayout::Board,
            "roadmap" => ViewLayout::Roadmap,
            _ => return Err(invalid("layout")),
        };
        Self::restore(
            row.header.record()?,
            row.project_id,
            &row.title,
            layout,
            &row.task_filter,
            order(row.sort_order)?,
        )
        .map_err(invalid)
    }
}
