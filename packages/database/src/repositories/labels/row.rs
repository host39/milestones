use jiff::Timestamp;
use milestones_core::{
    DomainError, DomainResult, Label, LabelAssignment, LabelFields, LabelScope, Record, WorkScope,
};
use uuid::Uuid;

use crate::repositories::record::rgb;

#[derive(sqlx::FromRow)]
struct Metadata {
    id: Uuid,
    owner_id: Uuid,
    created_at: i64,
    updated_at: i64,
    revision: i64,
}

impl Metadata {
    fn restore(self) -> DomainResult<Record> {
        Record::restore(
            self.owner_id,
            self.id,
            Timestamp::from_microsecond(self.created_at).map_err(invalid)?,
            Timestamp::from_microsecond(self.updated_at).map_err(invalid)?,
            self.revision,
            None,
        )
        .map_err(invalid)
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct LabelRow {
    #[sqlx(flatten)]
    metadata: Metadata,
    project_id: Option<Uuid>,
    name: String,
    color: i32,
    description: String,
}

#[derive(sqlx::FromRow)]
pub(crate) struct AssignmentRow {
    #[sqlx(flatten)]
    metadata: Metadata,
    label_id: Uuid,
}

pub(crate) fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.labels.row.invalid", error)
}

pub(crate) fn scope(project: Option<Uuid>) -> LabelScope {
    project.map_or(LabelScope::Shared, LabelScope::Project)
}

pub(crate) fn color(label: &Label) -> i32 {
    let [r, g, b] = label.color();
    i32::from_be_bytes([0, r, g, b])
}

impl TryFrom<LabelRow> for Label {
    type Error = DomainError;

    fn try_from(row: LabelRow) -> DomainResult<Self> {
        let fields = LabelFields {
            name: row.name,
            description: row.description,
            color: rgb(Some(row.color))
                .map_err(invalid)?
                .ok_or_else(|| invalid("color"))?,
        };
        Label::restore(row.metadata.restore()?, scope(row.project_id), fields).map_err(invalid)
    }
}

impl AssignmentRow {
    pub(crate) fn restore(self, work: WorkScope) -> DomainResult<LabelAssignment> {
        Ok(LabelAssignment::new(
            self.metadata.restore()?,
            work,
            self.label_id,
        ))
    }
}
