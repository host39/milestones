//! Read only the grouping key and selected value. The stream has one row per
//! matching task, including tasks without a value for the selected field.
mod deadline;

use std::collections::BTreeMap;

use futures_util::TryStreamExt;
use milestones_core::{
    AggregateBy, AggregateField, AggregateGroup, DomainError, DomainResult, NumberStats,
    ViewAggregates, ViewFilter,
};
use sqlx::{Postgres, QueryBuilder, Sqlite, Transaction};
use tokio::time::Instant;
use uuid::Uuid;

use crate::repositories::views::ordering::{read_error, sql};
use crate::repositories::views::sql::SOURCE_FIELD;
use crate::repositories::work::{parse_priority, parse_status};
use crate::repositories::{PgViewRepository, SqliteViewRepository};

fn range_error() -> DomainError {
    DomainError::business_rule(
        "The selected values exceed the supported numeric range.",
        "AGGREGATE_OUT_OF_RANGE",
    )
}

#[derive(Default)]
struct Accumulator {
    stats: NumberStats,
    correction: f64,
}

impl Accumulator {
    fn add(&mut self, value: Option<f64>) -> DomainResult<()> {
        let stats = &mut self.stats;
        if stats.task_count == (1 << 53) - 1 {
            return Err(range_error());
        }
        stats.task_count += 1;
        let Some(value) = value else { return Ok(()) };
        // Neumaier summation preserves small terms when large terms cancel.
        // Reject intermediate overflow instead of serializing a nonfinite value.
        let sum = stats.sum + value;
        if !sum.is_finite() {
            return Err(range_error());
        }
        self.correction += if stats.sum.abs() >= value.abs() {
            (stats.sum - sum) + value
        } else {
            (value - sum) + stats.sum
        };
        stats.sum = sum;
        stats.value_count += 1;
        stats.min = Some(stats.min.map_or(value, |v| v.min(value)));
        stats.max = Some(stats.max.map_or(value, |v| v.max(value)));
        Ok(())
    }

    fn finish(self) -> DomainResult<NumberStats> {
        let mut stats = self.stats;
        stats.sum += self.correction;
        if !stats.sum.is_finite() {
            return Err(range_error());
        }
        if stats.value_count > 0 {
            stats.average = Some(stats.sum / stats.value_count as f64);
        }
        Ok(stats)
    }
}

macro_rules! aggregates {
    ($repo:ident, $db:ty) => {
        impl $repo {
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
                        deadline::Read::new(self.pool.acquire().await.map_err(read_error)?);
                    let tx = read.begin(until).await?;
                    let result =
                        Self::aggregate_snapshot(tx, owner, project, view, filter, field, group_by)
                            .await;
                    read.reset().await?;
                    result
                })
                .await
            }

            async fn aggregate_snapshot(
                mut tx: Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                view: Uuid,
                filter: ViewFilter,
                field: AggregateField,
                group_by: Option<AggregateBy>,
            ) -> DomainResult<(i64, ViewAggregates)> {
                let (settings, filter) =
                    Self::resolve_tasks(&mut tx, owner, project, view, filter).await?;
                let mut query = QueryBuilder::<$db>::new("SELECT ");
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
                let mut overall = Accumulator::default();
                let mut groups = BTreeMap::<AggregateGroup, Accumulator>::new();
                let mut rows = query
                    .build_query_as::<(Option<String>, Option<f64>)>()
                    .persistent(filter.clauses().is_empty())
                    .fetch(&mut *tx);
                while let Some((key, value)) = rows.try_next().await.map_err(read_error)? {
                    overall.add(value)?;
                    // Let the outer deadline run even if every row is buffered.
                    if overall.stats.task_count.is_multiple_of(1024) {
                        tokio::task::yield_now().await;
                    }
                    let key = key.as_deref().unwrap_or_default();
                    let group = match group_by {
                        None => continue,
                        Some(AggregateBy::Status) => AggregateGroup::Status(parse_status(key)?),
                        Some(AggregateBy::Priority) => {
                            AggregateGroup::Priority(parse_priority(key)?)
                        }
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
    };
}

aggregates!(PgViewRepository, Postgres);
aggregates!(SqliteViewRepository, Sqlite);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_preserves_cancellation_and_rejects_overflow() -> DomainResult<()> {
        let mut stats = Accumulator::default();
        for n in [1e16, 1.0, -1e16] {
            stats.add(Some(n))?;
        }
        assert_eq!(stats.finish()?.sum, 1.0);
        let mut stats = Accumulator::default();
        stats.add(Some(f64::MAX))?;
        assert_eq!(
            stats.add(Some(f64::MAX)).unwrap_err().code(),
            "AGGREGATE_OUT_OF_RANGE"
        );
        let mut stats = Accumulator::default();
        stats.add(None)?;
        assert_eq!(
            stats.finish()?,
            NumberStats {
                task_count: 1,
                ..NumberStats::default()
            }
        );
        Ok(())
    }
}
