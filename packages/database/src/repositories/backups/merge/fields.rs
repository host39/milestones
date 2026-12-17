//! Only live children of newly reserved project_field records are inserted.
//! No upserts, revision increments or derived calendar generation during restore.
use milestones_core::{BackupField, FieldValue, MergeDraft};
use sqlx::{Postgres, QueryBuilder};
use uuid::Uuid;

use crate::repositories::backups::merge::{BATCH, Tx};
use crate::repositories::fields::field_type;

pub(super) async fn insert(tx: &mut Tx, owner: Uuid, data: &MergeDraft) -> sqlx::Result<()> {
    let fields = data.fields.values().collect::<Vec<_>>();
    for batch in fields.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO project_fields (owner_id,project_id,id,title,sort_order,field_type,unit,auto_duration_days,auto_break_days) ",
        );
        insert.push_values(batch, |mut row, field| {
            let definition = &field.definition;
            row.push_bind(owner)
                .push_bind(definition.project_id())
                .push_bind(definition.id())
                .push_bind(definition.title())
                .push_bind(i64::from(definition.order()))
                .push_bind(field_type(definition.field_type()))
                .push_bind(definition.unit())
                .push_bind(field.schedule.map(|s| s.duration_days()))
                .push_bind(field.schedule.map(|s| s.break_days()));
        });
        insert.build().execute(&mut **tx).await?;
    }
    options(tx, owner, &fields).await?;
    calendars(tx, owner, &fields).await?;
    values(tx, owner, &fields).await
}

async fn options(tx: &mut Tx, owner: Uuid, fields: &[&BackupField]) -> sqlx::Result<()> {
    let mut options = Vec::new();
    for field in fields {
        for (order, choice) in (0i32..).zip(&field.options) {
            options.push((&field.definition, order, choice));
        }
    }
    for batch in options.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO project_field_options (owner_id,project_id,field_id,id,sort_order,name,color,description) ",
        );
        insert.push_values(batch.iter().copied(), |mut row, (field, order, choice)| {
            let [r, g, b] = choice.color;
            row.push_bind(owner)
                .push_bind(field.project_id())
                .push_bind(field.id())
                .push_bind(choice.id)
                .push_bind(order)
                .push_bind(&choice.name)
                .push_bind(i32::from_be_bytes([0, r, g, b]))
                .push_bind(&choice.description);
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn calendars(tx: &mut Tx, owner: Uuid, fields: &[&BackupField]) -> sqlx::Result<()> {
    let mut cycles = Vec::new();
    for field in fields {
        // Carry the preceding inclusive end across SQL batch boundaries.
        let mut previous = None;
        for item in &field.iterations {
            cycles.push((&field.definition, item, previous));
            previous = Some(item.last_date);
        }
    }
    for batch in cycles.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO project_field_iterations (owner_id,project_id,field_id,id,ordinal,
            duration_days,first_date,last_date,previous_end,name) ",
        );
        insert.push_values(batch.iter().copied(), |mut row, (field, item, previous)| {
            row.push_bind(owner)
                .push_bind(field.project_id())
                .push_bind(field.id())
                .push_bind(item.id)
                .push_bind(item.ordinal)
                .push_bind(item.duration_days)
                .push_bind(item.first_date.to_string())
                .push_unseparated("::date")
                .push_bind(item.last_date.to_string())
                .push_unseparated("::date")
                .push_bind(previous.map(|d| d.to_string()))
                .push_unseparated("::date")
                .push_bind(item.name.as_deref());
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn values(tx: &mut Tx, owner: Uuid, fields: &[&BackupField]) -> sqlx::Result<()> {
    let mut values = Vec::new();
    for field in fields {
        for (&task, value) in &field.values {
            values.push((&field.definition, task, value));
        }
    }
    for batch in values.chunks(BATCH) {
        let mut insert = QueryBuilder::<Postgres>::new(
            "INSERT INTO task_field_values (owner_id,project_id,task_id,field_id,field_type,
            text_value,number_value,date_value,option_id,iteration_id) ",
        );
        insert.push_values(batch.iter().copied(), |mut row, (field, task, value)| {
            let (text, number, date, option, iteration) = match value {
                FieldValue::Text(s) => (Some(s.as_str()), None, None, None, None),
                FieldValue::Number(n) => (None, Some(*n), None, None, None),
                FieldValue::Date(d) => (None, None, Some(d.to_string()), None, None),
                FieldValue::SingleSelect(id) => (None, None, None, Some(*id), None),
                FieldValue::Iteration(id) => (None, None, None, None, Some(*id)),
            };
            row.push_bind(owner)
                .push_bind(field.project_id())
                .push_bind(task)
                .push_bind(field.id())
                .push_bind(field_type(field.field_type()))
                .push_bind(text)
                .push_bind(number)
                .push_bind(date)
                .push_unseparated("::date")
                .push_bind(option)
                .push_bind(iteration);
        });
        insert.build().execute(&mut **tx).await?;
    }
    Ok(())
}
