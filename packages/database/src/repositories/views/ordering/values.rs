//! Only live tasks matching the effective filter may contribute cells. Resolve
//! metadata and values in the same snapshot, including a hidden Board source.
use milestones_core::{
    DomainError, DomainResult, ProjectField, TaskValues, ViewFilter, ViewValues,
};
use sqlx::{Postgres, QueryBuilder, Sqlite};
use uuid::Uuid;

use crate::repositories::fields::FieldRow;
use crate::repositories::views::ordering::read_error;
use crate::repositories::{
    PgFieldRepository, PgViewRepository, SqliteFieldRepository, SqliteViewRepository,
};

const FIELDS: &str = "SELECT f.id, f.owner_id, r.created_at, r.updated_at, r.revision,
        f.project_id, f.title, f.field_type, f.unit, f.sort_order
    FROM view_visible_fields s
    JOIN project_fields f ON f.owner_id=s.owner_id AND f.project_id=s.project_id AND f.id=s.field_id
    JOIN records r ON r.owner_id=f.owner_id AND r.id=f.id AND r.kind=f.kind
    WHERE s.owner_id=$1 AND s.project_id=$2 AND s.view_id=$3 AND r.deleted_at IS NULL
    ORDER BY f.sort_order, f.id LIMIT 101";

const CELL_SOURCES: &str = " AS date_value, o.name AS option_name, i.name AS iteration_name, i.ordinal
    FROM work_items w JOIN records r USING(owner_id, id, kind)
    JOIN view_visible_fields s ON s.owner_id=w.owner_id AND s.project_id=w.project_id AND s.view_id=";

const VALUES: &str = "
    JOIN project_fields f ON f.owner_id=s.owner_id AND f.project_id=s.project_id AND f.id=s.field_id
    JOIN records fr ON fr.owner_id=f.owner_id AND fr.id=f.id AND fr.kind=f.kind AND fr.deleted_at IS NULL
    LEFT JOIN task_field_values v ON v.owner_id=w.owner_id AND v.project_id=w.project_id
        AND v.task_id=w.id AND v.field_id=f.id AND v.field_type=f.field_type
    LEFT JOIN project_field_options o ON o.owner_id=v.owner_id AND o.project_id=v.project_id
        AND o.field_id=v.field_id AND o.id=v.option_id AND o.sort_order IS NOT NULL
    LEFT JOIN project_field_iterations i ON i.owner_id=v.owner_id AND i.project_id=v.project_id
        AND i.field_id=v.field_id AND i.id=v.iteration_id";

#[derive(sqlx::FromRow)]
struct Cell {
    task_id: Uuid,
    revision: i64,
    text_value: Option<String>,
    number_value: Option<f64>,
    date_value: Option<String>,
    option_name: Option<String>,
    iteration_name: Option<String>,
    ordinal: Option<i32>,
}

impl Cell {
    fn display(self) -> Option<String> {
        if let Some(mut text) = self.text_value {
            if let Some((index, _)) = text.char_indices().nth(160) {
                text.truncate(index);
                text.push('…');
            }
            return Some(text);
        }
        self.number_value
            .map(|n| {
                if n != 0.0 && !(1e-6..1e21).contains(&n.abs()) {
                    format!("{n:e}")
                } else {
                    n.to_string()
                }
            })
            .or(self.date_value)
            .or(self.option_name)
            .or(self.iteration_name)
            .or_else(|| self.ordinal.map(|n| format!("Iteration {n}")))
    }
}

// Both queries order fields by project order and ID. Group by task identity
// so an inconsistent result can never shift a value onto the next task.
fn task_values(rows: Vec<Cell>, field_count: usize) -> DomainResult<Vec<TaskValues>> {
    let mut items: Vec<TaskValues> = Vec::with_capacity(rows.len() / field_count);
    for cell in rows {
        match items.last_mut() {
            Some(item) if item.task_id == cell.task_id => item.values.push(cell.display()),
            _ => items.push(TaskValues {
                task_id: cell.task_id,
                task_revision: cell.revision,
                values: vec![cell.display()],
            }),
        }
    }
    if items.iter().any(|row| row.values.len() != field_count) {
        return Err(DomainError::internal(
            "database.views.values.invalid",
            "field count",
        ));
    }
    Ok(items)
}

macro_rules! projection {
    ($repo:ident, $db:ty, $fields:ident) => {
        impl $repo {
            pub(in crate::repositories::views) async fn read_values(
                &self, owner: Uuid, project: Uuid, view: Uuid, filter: ViewFilter, tasks: &[Uuid],
            ) -> DomainResult<(i64, ViewValues)> {
                let mut tx = self.pool.begin_with(Self::SNAPSHOT).await.map_err(read_error)?;
                let (settings, filter) = Self::resolve_tasks(&mut tx, owner, project, view, filter).await?;
                let fields = sqlx::query_as::<_, FieldRow>(FIELDS)
                    .bind(owner).bind(project).bind(view)
                    .fetch_all(&mut *tx).await.map_err(read_error)?
                    .into_iter().map(ProjectField::try_from).collect::<DomainResult<Vec<_>>>()?;
                if fields.is_empty() || fields.len() > 100 || settings.layout == "roadmap" {
                    return Err(DomainError::business_rule("Select visible fields on a Table or Board.", "VISIBLE_FIELDS_REQUIRED"));
                }
                ViewValues::check_size(tasks.len(), fields.len())?;
                let board_field_revision = match settings.board_column_field_id {
                    Some(id) => Some($fields::load_field(&mut tx, owner, project, id).await?.record().revision()),
                    None => None,
                };
                // Fetch one extra scalar to distinguish truncated text from exactly 160 characters.
                let mut query = QueryBuilder::<$db>::new(
                    "SELECT w.id AS task_id, r.revision, substr(v.text_value,1,161) AS text_value, v.number_value, ");
                query.push(Self::VALUE_DATE).push(CELL_SOURCES).push_bind(view).push(VALUES);
                Self::restrict_tasks(&mut query, owner, project, &filter);
                query.push(" AND w.id IN (");
                let mut ids = query.separated(", ");
                for &task in tasks {
                    ids.push_bind(task);
                }
                ids.push_unseparated(") ORDER BY w.id, f.sort_order, f.id");
                let rows = query.build_query_as::<Cell>().persistent(false)
                    .fetch_all(&mut *tx).await.map_err(read_error)?;
                tx.commit().await.map_err(read_error)?;
                let items = task_values(rows, fields.len())?;
                Ok((settings.revision, ViewValues { board_field_revision, fields, items }))
            }
        }
    };
}

projection!(PgViewRepository, Postgres, PgFieldRepository);
projection!(SqliteViewRepository, Sqlite, SqliteFieldRepository);
