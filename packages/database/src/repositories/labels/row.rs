use jiff::Timestamp;
use milestones_core::{
    AppLink, AppLinks, DomainError, DomainResult, Label, LabelAssignment, LabelFields, LabelScope,
    Record, WorkScope,
};
use sqlx::types::Json;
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
    label_links: Json<Vec<[String; 3]>>,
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
        let links = decode_label_links(row.label_links.0)?;
        Label::restore_with_links(
            row.metadata.restore()?,
            scope(row.project_id),
            fields,
            links,
        )
        .map_err(invalid)
    }
}

pub(crate) fn decode_label_links(rows: Vec<[String; 3]>) -> DomainResult<AppLinks> {
    let mut links = AppLinks::default();
    for [app, server, id] in rows {
        links
            .insert(AppLink::new(app.parse().map_err(invalid)?, server, id)?)
            .map_err(invalid)?;
    }
    milestones_core::validate_label_links(&links)?;
    Ok(links)
}

pub(crate) fn encode_label_links(links: &AppLinks) -> Json<Vec<[String; 3]>> {
    Json(
        links
            .as_slice()
            .iter()
            .map(|link| {
                [
                    link.app().as_str().to_owned(),
                    link.server().to_owned(),
                    link.id().to_owned(),
                ]
            })
            .collect(),
    )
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
