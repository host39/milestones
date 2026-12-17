//! The project lock serializes changes to the field and its set of values.
//! Lock the affected task records by ID before checking every captured revision.
use crate::repositories::activity::activity_error;
use crate::repositories::fields::{check, invalid, sql, write_error};
use crate::repositories::record::{HeaderRow, stale};
use crate::repositories::{PgFieldRepository, SqliteFieldRepository};
use milestones_core::{
    CapturedTasks, DomainResult, Edit, FieldConversion, MAX_CONVERSION_VALUES, ProjectField,
};
use sqlx::{Postgres, QueryBuilder, Sqlite, Transaction};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct StoredValue {
    #[sqlx(flatten)]
    header: HeaderRow,
    deleted_at: Option<i64>,
    text_value: Option<String>,
}

const REMOVE: &str = "DELETE FROM task_field_values WHERE owner_id=$1 AND project_id=$2 AND field_id=$3 AND field_type='text'";
const CONVERT: &str = "UPDATE project_fields SET field_type='single_select' WHERE owner_id=$1 AND project_id=$2 AND id=$3 AND field_type='text'";
const ASSIGN: &str =
    "INSERT INTO task_field_values (owner_id,project_id,field_id,task_id,field_type,option_id) ";

macro_rules! live_tasks {
    () => {
        " WHERE owner_id=$1 AND kind='task' AND deleted_at IS NULL
             AND id IN (SELECT task_id FROM task_field_values WHERE owner_id=$1 AND project_id=$2 AND field_id=$3)"
    };
}

const ADVANCE: &str = concat!(
    "UPDATE records SET revision=revision+1, updated_at=$4",
    live_tasks!(),
    " AND updated_at <= $4 AND revision < 9223372036854775807"
);
const ACTIVITY: &str = concat!(
    "INSERT INTO record_activity
    (owner_id,record_id,kind,user_id,revision,occurred_at,custom_fields)
    SELECT owner_id,id,kind,$1,revision,updated_at,TRUE FROM records",
    live_tasks!()
);

fn count(actual: u64, expected: usize) -> DomainResult<()> {
    if usize::try_from(actual).map_err(invalid)? != expected {
        return Err(stale());
    }
    Ok(())
}

macro_rules! conversion {
    ($name:ident,$db:ty,$lock:literal) => {
        impl $name {
            pub(super) async fn convert(
                &self,
                project: Uuid,
                edit: Edit,
                tasks: CapturedTasks,
            ) -> DomainResult<ProjectField> {
                let (mut tx, parent) = self.begin(edit.owner, project).await?;
                let mut field = Self::load_field(&mut tx, edit.owner, project, edit.id).await?;
                let rows = sqlx::query_as::<_, StoredValue>(concat!(
                    "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                            r.deleted_at, v.text_value
                     FROM task_field_values v JOIN records r
                       ON r.id = v.task_id AND r.owner_id = v.owner_id AND r.kind = v.task_kind
                     WHERE v.owner_id = $1 AND v.project_id = $2 AND v.field_id = $3
                     ORDER BY r.id LIMIT $4 ",
                    $lock
                ))
                .bind(edit.owner)
                .bind(project)
                .bind(edit.id)
                .bind(i64::try_from(MAX_CONVERSION_VALUES + 1).map_err(invalid)?)
                .fetch_all(&mut *tx)
                .await
                .map_err(write_error)?;
                let values = rows
                    .into_iter()
                    .map(|row| Ok((row.header.with_deletion(row.deleted_at)?, row.text_value)))
                    .collect::<DomainResult<Vec<_>>>()?;
                if let Some(plan) = tasks.prepare(&mut field, parent, edit, values)? {
                    Self::save_field(&mut tx, edit, field.record()).await?;
                    Self::convert_values(&mut tx, project, edit, &plan).await?;
                    Self::advance(&mut tx, parent, edit).await?;
                }
                tx.commit().await.map_err(write_error)?;
                Ok(field)
            }

            async fn convert_values(
                tx: &mut Transaction<'_, $db>,
                project: Uuid,
                edit: Edit,
                plan: &FieldConversion,
            ) -> DomainResult<()> {
                // Keep both immediate typed foreign keys valid throughout the transaction.
                let removed = sqlx::query(REMOVE)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                count(removed.rows_affected(), plan.assignments.len())?;
                let changed = sqlx::query(CONVERT)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                check(changed.rows_affected())?;
                // At most 800 bindings per statement on either driver.
                for batch in plan.options.chunks(100) {
                    let mut insert = QueryBuilder::<$db>::new(sql::INSERT_OPTIONS);
                    insert.push_values(batch, |mut row, (order, choice)| {
                        let [red, green, blue] = choice.color;
                        row.push_bind(edit.owner)
                            .push_bind(project)
                            .push_bind(edit.id)
                            .push_bind(choice.id)
                            .push_bind(*order)
                            .push_bind(&choice.name)
                            .push_bind(i32::from_be_bytes([0, red, green, blue]))
                            .push_bind(&choice.description);
                    });
                    let saved = insert
                        .build()
                        .execute(&mut **tx)
                        .await
                        .map_err(write_error)?;
                    count(saved.rows_affected(), batch.len())?;
                }
                for batch in plan.assignments.chunks(100) {
                    let mut insert = QueryBuilder::<$db>::new(ASSIGN);
                    insert.push_values(batch, |mut row, (task, option)| {
                        row.push_bind(edit.owner)
                            .push_bind(project)
                            .push_bind(edit.id)
                            .push_bind(*task)
                            .push("'single_select'")
                            .push_bind(*option);
                    });
                    let saved = insert
                        .build()
                        .execute(&mut **tx)
                        .await
                        .map_err(write_error)?;
                    count(saved.rows_affected(), batch.len())?;
                }
                if plan.live_count != 0 {
                    let saved = sqlx::query(ADVANCE)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .bind(edit.at.as_microsecond())
                        .execute(&mut **tx)
                        .await
                        .map_err(write_error)?;
                    count(saved.rows_affected(), plan.live_count)?;
                    let logged = sqlx::query(ACTIVITY)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .execute(&mut **tx)
                        .await
                        .map_err(activity_error)?;
                    count(logged.rows_affected(), plan.live_count)?;
                }
                Ok(())
            }
        }
    };
}

conversion!(PgFieldRepository, Postgres, "FOR UPDATE OF r");
conversion!(SqliteFieldRepository, Sqlite, "");
