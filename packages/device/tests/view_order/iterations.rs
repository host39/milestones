use jiff::civil::date;
use milestones_core::{
    DomainResult, FieldChange, FieldType, FieldValue, Iteration, IterationBatch, NewField,
    PaginationOptions, ProjectPatch, ViewChange, ViewFilter, ViewPatch,
};
use uuid::Uuid;

use crate::common::TestResult;
use crate::{Plan, Store};

impl Store {
    async fn calendar(
        &self,
        project: Uuid,
        title: &str,
        batch: IterationBatch,
    ) -> DomainResult<(Uuid, Vec<Iteration>)> {
        let current = self.projects.get(self.owner, project).await?;
        let field = self
            .fields
            .create(
                self.edit(project, current.record().revision()),
                NewField {
                    title: title.into(),
                    field_type: FieldType::Iteration,
                    unit: None,
                    order: None,
                },
            )
            .await?;
        let (_, cycles) = self
            .fields
            .append_iterations(project, self.edit(field.id(), 1), batch)
            .await?;
        Ok((field.id(), cycles))
    }

    async fn assign_cycle(
        &self,
        project: Uuid,
        field: Uuid,
        task: Uuid,
        revision: i64,
        cycle: &Iteration,
    ) -> DomainResult<()> {
        self.fields
            .set_value(
                project,
                field,
                2,
                self.edit(task, revision),
                Some(&FieldValue::Iteration(cycle.id)),
            )
            .await?;
        Ok(())
    }

    pub(super) async fn iteration_filters(&self) -> TestResult {
        let plan = self.plan().await?;
        let Plan {
            project, a, b, c, ..
        } = plan;
        let (first, cycles) = self
            .calendar(
                project,
                "Releases",
                IterationBatch {
                    first_date: date(2028, 2, 24),
                    duration_days: 2,
                    count: 3,
                    break_days: 1,
                },
            )
            .await?;
        let (second, other_cycles) = self
            .calendar(
                project,
                "Sprints",
                IterationBatch {
                    first_date: date(2028, 2, 29),
                    duration_days: 1,
                    count: 1,
                    break_days: 0,
                },
            )
            .await?;
        self.assign_cycle(project, first, a, 1, &cycles[1]).await?;
        self.assign_cycle(project, first, b, 1, &cycles[2]).await?;
        self.assign_cycle(project, first, c, 1, &cycles[0]).await?;
        self.assign_cycle(project, second, b, 2, &other_cycles[0])
            .await?;

        self.check_iteration_filters(plan).await?;
        self.fields
            .change(
                project,
                self.edit(second, 2),
                FieldChange::Delete { task_count: 1 },
            )
            .await?;
        self.check_archived_iteration_filter(plan).await
    }

    async fn check_iteration_filters(&self, plan: Plan) -> TestResult {
        let Plan {
            project,
            table,
            a,
            b,
            c,
            ..
        } = plan;
        for (query, expected) in [
            ("iteration:@current", vec![b]),
            ("iteration:@next", vec![b]),
            ("iteration:@previous", vec![a]),
            ("iteration:@previous,@current,@next", vec![a, b]),
            ("-iteration:@current,@previous", vec![c]),
        ] {
            let filter = ViewFilter::parse(Some(query), date(2028, 2, 29), Uuid::nil())?;
            let (_, page) = self
                .views
                .tasks(
                    self.owner,
                    project,
                    table,
                    filter,
                    PaginationOptions::default(),
                )
                .await?;
            assert_eq!(page.total, expected.len() as u64);
            assert_eq!(
                page.items.iter().map(|task| task.id()).collect::<Vec<_>>(),
                expected
            );
        }
        let filter = ViewFilter::parse(Some("iteration:@current"), date(2028, 2, 28), Uuid::nil())?;
        let (_, inclusive) = self
            .views
            .tasks(
                self.owner,
                project,
                table,
                filter,
                PaginationOptions::default(),
            )
            .await?;
        assert_eq!(inclusive.items[0].id(), a);
        Ok(())
    }

    async fn check_archived_iteration_filter(&self, plan: Plan) -> TestResult {
        let Plan {
            project, table, a, ..
        } = plan;
        self.views
            .change(
                project,
                self.edit(table, 1),
                ViewChange::update(ViewPatch {
                    filter: Some("iteration:@current,@previous".into()),
                    ..ViewPatch::default()
                }),
            )
            .await?;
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

        let saved = || ViewFilter::Saved {
            today: date(2028, 2, 29),
            account: Uuid::nil(),
        };
        let (revision, page) = self
            .views
            .tasks(
                self.owner,
                project,
                table,
                saved(),
                PaginationOptions {
                    limit: 1,
                    offset: 0,
                },
            )
            .await?;
        assert_eq!((revision, page.total, page.items[0].id()), (2, 1, a));
        let hidden = self
            .views
            .tasks(
                self.other,
                project,
                table,
                saved(),
                PaginationOptions::default(),
            )
            .await;
        assert_eq!(hidden.unwrap_err().code(), "ENTITY_NOT_FOUND");
        Ok(())
    }
}
