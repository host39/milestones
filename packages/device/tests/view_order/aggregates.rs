use jiff::civil::date;
use milestones_core::{
    AggregateBy, AggregateField, AggregateGroup, DomainResult, Estimate, FieldChange, FieldType,
    FieldValue, NumberStats, Priority, ProjectPatch, TaskStatus, ViewChange, ViewFilter, ViewPatch,
    WorkParent, WorkPatch,
};
use uuid::Uuid;

use crate::{Plan, Store};

fn saved() -> ViewFilter {
    ViewFilter::Saved {
        today: date(2028, 2, 29),
        account: Uuid::nil(),
    }
}

impl Store {
    pub(super) async fn aggregates(&self) -> DomainResult<()> {
        self.estimate_aggregates().await?;
        self.aggregate_scope().await?;
        let plan = self.plan().await?;
        self.prepare_filters(plan).await?;
        let Plan {
            project,
            table,
            a,
            c,
            ..
        } = plan;
        let id = self.make_field(project, FieldType::Number).await?.id();
        for (task, value) in [(a, -3.25), (c, 0.0)] {
            self.fields
                .set_value(
                    project,
                    id,
                    1,
                    self.edit(task, 2),
                    Some(&FieldValue::Number(value)),
                )
                .await?;
        }
        let field = AggregateField::Number(id);
        self.views
            .change(
                project,
                self.edit(table, 1),
                ViewChange::update(ViewPatch {
                    filter: Some(format!("number.{id}:<=0")),
                    ..ViewPatch::default()
                }),
            )
            .await?;
        let (revision, result) = self
            .views
            .aggregates(
                self.owner,
                project,
                table,
                saved(),
                field,
                Some(AggregateBy::Priority),
            )
            .await?;
        assert_eq!(revision, 2);
        assert_eq!(
            result.overall,
            NumberStats {
                task_count: 2,
                value_count: 2,
                sum: -3.25,
                average: Some(-1.625),
                min: Some(-3.25),
                max: Some(0.0)
            }
        );
        assert_eq!(result.groups.len(), 2);
        assert_eq!(result.groups[0].0, AggregateGroup::Priority(Priority::High));
        assert_eq!(result.groups[0].1.sum, -3.25);
        assert_eq!(
            result.groups[1].0,
            AggregateGroup::Priority(Priority::Urgent)
        );
        assert_eq!(result.groups[1].1.average, Some(0.0));

        let current = self.projects.get(self.owner, project).await?;
        self.projects
            .update(
                self.edit(project, current.record().revision()),
                ProjectPatch {
                    archived: Some(true),
                    ..ProjectPatch::default()
                },
            )
            .await?;
        let all = ViewFilter::parse(Some(""), date(2028, 2, 29), Uuid::nil())?;
        let (_, unfiltered) = self
            .views
            .aggregates(
                self.owner,
                project,
                table,
                all,
                field,
                Some(AggregateBy::Status),
            )
            .await?;
        // The deleted task and subtask from prepare_filters remain excluded.
        assert_eq!(
            unfiltered.overall,
            NumberStats {
                task_count: 3,
                ..result.overall
            }
        );
        assert_eq!(unfiltered.groups.len(), 3);
        assert_eq!(
            unfiltered.groups[2],
            (
                AggregateGroup::Status(TaskStatus::Done),
                NumberStats {
                    task_count: 1,
                    ..NumberStats::default()
                }
            )
        );
        Ok(())
    }

    async fn estimate_aggregates(&self) -> DomainResult<()> {
        let Plan {
            project,
            table,
            a,
            b,
            ..
        } = self.plan().await?;
        for revision in 4..102 {
            self.add(project, revision, 100).await?;
        }
        for (task, points) in [(a, 0.0), (b, 3.5)] {
            self.work
                .update(
                    WorkParent::Project(project),
                    self.edit(task, 1),
                    WorkPatch {
                        estimate: Some(Some(Estimate::new(points)?)),
                        ..WorkPatch::default()
                    },
                )
                .await?;
        }
        let field = AggregateField::Estimate;
        let (_, result) = self
            .views
            .aggregates(self.owner, project, table, saved(), field, None)
            .await?;
        assert!(result.groups.is_empty());
        assert_eq!(
            result.overall,
            NumberStats {
                task_count: 101,
                value_count: 2,
                sum: 3.5,
                average: Some(1.75),
                min: Some(0.0),
                max: Some(3.5)
            }
        );
        let filter = ViewFilter::parse(Some("estimate:>3.5"), date(2028, 2, 29), Uuid::nil())?;
        let (_, empty) = self
            .views
            .aggregates(
                self.owner,
                project,
                table,
                filter,
                field,
                Some(AggregateBy::Priority),
            )
            .await?;
        assert_eq!(empty.overall, NumberStats::default());
        assert!(empty.groups.is_empty());
        Ok(())
    }

    async fn aggregate_scope(&self) -> DomainResult<()> {
        let Plan {
            project,
            table,
            a,
            b,
            ..
        } = self.plan().await?;
        let other = self.plan().await?;
        let foreign = self
            .make_field(other.project, FieldType::Number)
            .await?
            .id();
        let wrong = self.make_field(project, FieldType::Text).await?.id();
        let id = self.make_field(project, FieldType::Number).await?.id();
        for task in [a, b] {
            self.fields
                .set_value(
                    project,
                    id,
                    1,
                    self.edit(task, 1),
                    Some(&FieldValue::Number(f64::MAX)),
                )
                .await?;
        }
        let field = AggregateField::Number(id);
        for (owner, view, code) in [
            (self.other, table, "ENTITY_NOT_FOUND"),
            (self.owner, other.table, "ENTITY_NOT_FOUND"),
            (self.owner, table, "AGGREGATE_OUT_OF_RANGE"),
        ] {
            let error = self
                .views
                .aggregates(owner, project, view, saved(), field, None)
                .await
                .unwrap_err();
            assert_eq!(error.code(), code);
        }
        self.fields
            .change(
                project,
                self.edit(id, 1),
                FieldChange::Delete { task_count: 2 },
            )
            .await?;
        for invalid in [id, foreign, wrong, Uuid::now_v7()] {
            let error = self
                .views
                .aggregates(
                    self.owner,
                    project,
                    table,
                    saved(),
                    AggregateField::Number(invalid),
                    None,
                )
                .await
                .unwrap_err();
            assert_eq!(error.code(), "VALIDATION_ERROR");
        }
        Ok(())
    }
}
