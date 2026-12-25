//! Read only the grouping key and selected value. The stream has one row per
//! matching task, including tasks without a value for the selected field.
mod iterations;

use std::collections::BTreeMap;

use futures_util::TryStreamExt;
use milestones_core::{
    AggregateBy, AggregateField, AggregateGroup, DomainError, DomainResult, NumberSum,
    ViewAggregates, ViewFilter,
};
use sqlx::{Postgres, QueryBuilder, Transaction};
use tokio::time::Instant;
use uuid::Uuid;

use crate::repositories::PgViewRepository;
use crate::repositories::read as deadline;
use crate::repositories::views::ordering::{read_error, sql};
use crate::repositories::views::sql::SOURCE_FIELD;
use crate::repositories::work::{parse_priority, parse_status};

impl PgViewRepository {
    pub(in crate::repositories::views) async fn read_aggregates(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        field: AggregateField,
        group_by: Option<AggregateBy>,
    ) -> DomainResult<(i64, ViewAggregates)> {
        let until = Instant::now() + deadline::BUDGET;
        deadline::run(until, async {
            let mut read =
                deadline::Read::new(&self.pool, self.pool.acquire().await.map_err(read_error)?);
            let tx = read.begin(until).await?;
            let result =
                Self::aggregate_snapshot(tx, owner, project, view, filter, field, group_by).await;
            read.reset();
            result
        })
        .await
    }

    async fn aggregate_snapshot(
        mut tx: Transaction<'_, Postgres>,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: ViewFilter,
        field: AggregateField,
        group_by: Option<AggregateBy>,
    ) -> DomainResult<(i64, ViewAggregates)> {
        let (settings, filter) = Self::resolve_tasks(&mut tx, owner, project, view, filter).await?;
        let mut query = QueryBuilder::<Postgres>::new("SELECT ");
        query.push(match group_by {
            Some(AggregateBy::Status) => "w.status, ",
            Some(AggregateBy::Priority) => "w.priority, ",
            None => "CAST(NULL AS TEXT), ",
        });
        match field {
            AggregateField::Estimate => {
                query.push("w.estimate_points").push(sql::ROWS);
            }
            AggregateField::Number(id) => {
                let kind = sqlx::query_scalar::<_, String>(SOURCE_FIELD)
                    .bind(owner)
                    .bind(project)
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(read_error)?;
                if kind.as_deref() != Some("number") {
                    return Err(DomainError::validation(
                        "Choose a live Number field from this project.",
                    )
                    .with_field("field"));
                }
                query
                    .push("n.number_value")
                    .push(sql::ROWS)
                    .push(
                        "LEFT JOIN task_field_values n ON n.owner_id = w.owner_id
                        AND n.project_id = w.project_id AND n.task_id = w.id
                        AND n.field_id = ",
                    )
                    .push_bind(id);
            }
        }
        Self::restrict_tasks(&mut query, owner, project, &filter);
        // Keep arithmetic independent of the view's sort and manual rank.
        query.push(" ORDER BY w.id");
        let mut overall = NumberSum::default();
        let mut groups = BTreeMap::<AggregateGroup, NumberSum>::new();
        let mut rows = query
            .build_query_as::<(Option<String>, Option<f64>)>()
            .persistent(filter.is_empty())
            .fetch(&mut *tx);
        while let Some((key, value)) = rows.try_next().await.map_err(read_error)? {
            overall.add(value)?;
            // Let the outer deadline run even if every row is buffered.
            if overall.task_count().is_multiple_of(1024) {
                tokio::task::yield_now().await;
            }
            let key = key.as_deref().unwrap_or_default();
            let group = match group_by {
                None => continue,
                Some(AggregateBy::Status) => AggregateGroup::Status(parse_status(key)?),
                Some(AggregateBy::Priority) => AggregateGroup::Priority(parse_priority(key)?),
            };
            groups.entry(group).or_default().add(value)?;
        }
        drop(rows);
        tx.commit().await.map_err(read_error)?;
        let overall = overall.finish()?;
        let groups = groups
            .into_iter()
            .map(|(key, stats)| Ok((key, stats.finish()?)))
            .collect::<DomainResult<_>>()?;
        Ok((settings.revision, ViewAggregates { overall, groups }))
    }
}
