use jiff::{Timestamp, civil::date};
use milestones_core::{
    DomainResult, Edit, FieldType, FieldValue, NewField, PaginationOptions, RoadmapEdit, Schedule,
    TaskStatus, ViewChange, ViewPatch, WorkParent, WorkScope,
};
use uuid::Uuid;

use crate::{Plan, Store, done};

fn range(task_id: Uuid, task_revision: i64) -> RoadmapEdit {
    RoadmapEdit {
        task_id,
        task_revision,
        start: Some(date(2028, 2, 20)),
        end: Some(date(2028, 2, 29)),
    }
}

impl Store {
    async fn date_field(&self, project: Uuid, title: &str) -> DomainResult<Uuid> {
        let current = self.projects.get(self.owner, project).await?;
        Ok(self
            .fields
            .create(
                self.edit(project, current.record().revision()),
                NewField {
                    title: title.into(),
                    field_type: FieldType::Date,
                    unit: None,
                    order: None,
                },
            )
            .await?
            .id())
    }

    async fn date_sources(
        &self,
        plan: Plan,
        revision: i64,
        start: Option<Uuid>,
        end: Option<Uuid>,
    ) -> DomainResult<Edit> {
        let view = self
            .views
            .change(
                plan.project,
                self.edit(plan.roadmap, revision),
                ViewChange::Update(ViewPatch {
                    roadmap_start_field_id: Some(start),
                    roadmap_end_field_id: Some(end),
                    ..ViewPatch::default()
                }),
            )
            .await?;
        Ok(self.edit(plan.roadmap, view.record().revision()))
    }

    pub(super) async fn roadmap_dates(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let project = plan.project;
        let start = self.date_field(project, "Kickoff").await?;
        let end = self.date_field(project, "Target").await?;
        let edit = self.date_sources(plan, 1, Some(start), Some(end)).await?;
        self.invalid_dates(plan, edit, [start, end]).await?;
        let dates = range(plan.a, 1);
        let cursor = self.changes.cursor(self.owner).await?;
        assert_eq!(self.views.set_dates(project, edit, dates).await?, 2);
        assert_eq!(
            self.views
                .set_dates(project, edit, range(plan.a, 2))
                .await?,
            2
        );
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 1);
        for (field, day) in [(start, dates.start), (end, dates.end)] {
            assert_eq!(
                self.fields
                    .value(self.owner, project, plan.a, field)
                    .await?,
                (2, day.map(FieldValue::Date))
            );
        }
        self.shift_dates(plan, edit, start, end).await?;
        self.point_dates(plan, start, end).await?;
        self.mixed_dates(plan, end).await
    }

    async fn shift_dates(
        &self,
        plan: Plan,
        edit: Edit,
        start: Uuid,
        end: Uuid,
    ) -> DomainResult<()> {
        let project = plan.project;
        let shifted = RoadmapEdit {
            start: Some(date(2028, 3, 1)),
            end: Some(date(2028, 3, 10)),
            ..range(plan.a, 2)
        };
        assert_eq!(self.views.set_dates(project, edit, shifted).await?, 3);
        let history = self
            .work
            .activity(
                self.owner,
                WorkScope {
                    parent: WorkParent::Project(project),
                    item_id: plan.a,
                },
                PaginationOptions::default(),
            )
            .await?;
        assert_eq!(
            history
                .items
                .iter()
                .filter(|item| item.changed_fields == ["customFields"])
                .count(),
            2
        );
        let resize = RoadmapEdit {
            task_revision: 3,
            end: Some(date(2028, 3, 8)),
            ..shifted
        };
        assert_eq!(self.views.set_dates(project, edit, resize).await?, 4);
        for (field, day) in [(start, shifted.start), (end, resize.end)] {
            assert_eq!(
                self.fields
                    .value(self.owner, project, plan.a, field)
                    .await?,
                (4, day.map(FieldValue::Date))
            );
        }
        Ok(())
    }

    async fn invalid_dates(&self, plan: Plan, edit: Edit, fields: [Uuid; 2]) -> DomainResult<()> {
        let unrelated = self.plan().await?;
        let project = plan.project;
        let dates = range(plan.a, 1);
        let cursor = self.changes.cursor(self.owner).await?;
        let fail = Edit {
            at: Timestamp::from_microsecond(99).expect("valid time"),
            ..edit
        };
        for (condition, input, code) in [
            (self.edit(plan.table, 1), dates, "ROADMAP_REQUIRED"),
            (self.edit(plan.roadmap, 1), dates, "STALE_REVISION"),
            (
                Edit {
                    owner: self.other,
                    ..edit
                },
                dates,
                "ENTITY_NOT_FOUND",
            ),
            (edit, range(unrelated.a, 1), "ENTITY_NOT_FOUND"),
            (edit, range(plan.a, 2), "STALE_REVISION"),
            (
                edit,
                RoadmapEdit {
                    start: dates.end,
                    end: dates.start,
                    ..dates
                },
                "VALIDATION_ERROR",
            ),
            (fail, dates, "INTERNAL_ERROR"),
        ] {
            assert_eq!(
                self.views
                    .set_dates(project, condition, input)
                    .await
                    .unwrap_err()
                    .code(),
                code
            );
        }
        for field in fields {
            assert_eq!(
                self.fields
                    .value(self.owner, project, plan.a, field)
                    .await?,
                (1, None)
            );
        }
        assert_eq!(self.changes.cursor(self.owner).await?, cursor);
        Ok(())
    }

    async fn point_dates(&self, plan: Plan, start: Uuid, end: Uuid) -> DomainResult<()> {
        let project = plan.project;
        let edit = self.date_sources(plan, 2, Some(start), Some(start)).await?;
        self.views
            .move_task(project, self.edit(plan.board, 1), done(plan.c, None))
            .await?;
        self.fields
            .set_value(
                project,
                end,
                self.edit(plan.c, 2),
                Some(&FieldValue::Date(date(2028, 3, 2))),
            )
            .await?;
        let input = range(plan.c, 3);
        for invalid in [
            input,
            RoadmapEdit {
                start: None,
                ..input
            },
        ] {
            assert_eq!(
                self.views
                    .set_dates(project, edit, invalid)
                    .await
                    .unwrap_err()
                    .code(),
                "VALIDATION_ERROR"
            );
        }
        let point = RoadmapEdit {
            end: input.start,
            ..input
        };
        assert_eq!(self.views.set_dates(project, edit, point).await?, 4);
        assert_eq!(
            self.fields
                .value(self.owner, project, plan.c, start)
                .await?,
            (4, input.start.map(FieldValue::Date))
        );
        let prior = self.projects.get(self.owner, project).await?;
        let clear = RoadmapEdit {
            task_revision: 4,
            start: None,
            end: None,
            ..point
        };
        assert_eq!(self.views.set_dates(project, edit, clear).await?, 5);
        assert_eq!(
            self.fields
                .value(self.owner, project, plan.c, start)
                .await?,
            (5, None)
        );
        assert_eq!(
            self.fields.value(self.owner, project, plan.c, end).await?,
            (5, Some(FieldValue::Date(date(2028, 3, 2))))
        );
        let task = self
            .work
            .get(self.owner, WorkParent::Project(project), plan.c)
            .await?;
        assert_eq!(task.status(), TaskStatus::Done);
        let after = self.projects.get(self.owner, project).await?;
        assert_eq!(after.record(), prior.record());
        assert_eq!(after.status(), prior.status());
        Ok(())
    }

    async fn mixed_dates(&self, plan: Plan, end: Uuid) -> DomainResult<()> {
        let project = plan.project;
        let built_in = self.date_sources(plan, 3, None, None).await?;
        let dates = range(plan.b, 1);
        assert_eq!(self.views.set_dates(project, built_in, dates).await?, 2);
        let edit = self.date_sources(plan, 4, None, Some(end)).await?;
        let cursor = self.changes.cursor(self.owner).await?;
        // The visible dates are ordered, but the hidden ordinary due date is earlier.
        let invalid = RoadmapEdit {
            start: Some(date(2028, 3, 1)),
            end: Some(date(2028, 3, 2)),
            ..range(plan.b, 2)
        };
        assert_eq!(
            self.views
                .set_dates(project, edit, invalid)
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR"
        );
        let mixed = RoadmapEdit {
            start: Some(date(2028, 2, 21)),
            ..invalid
        };
        let fail = Edit {
            at: Timestamp::from_microsecond(99).expect("valid time"),
            ..edit
        };
        assert_eq!(
            self.views
                .set_dates(project, fail, mixed)
                .await
                .unwrap_err()
                .code(),
            "INTERNAL_ERROR"
        );
        self.check_mixed_rollback(plan, end, dates).await?;
        assert_eq!(self.changes.cursor(self.owner).await?, cursor);
        assert_eq!(self.views.set_dates(project, edit, mixed).await?, 3);
        let task = self
            .work
            .get(self.owner, WorkParent::Project(project), plan.b)
            .await?;
        assert_eq!(
            task.fields().details.schedule,
            Schedule::new(mixed.start, dates.end)?
        );
        assert_eq!(
            self.fields.value(self.owner, project, plan.b, end).await?,
            (3, mixed.end.map(FieldValue::Date))
        );
        let history = self
            .work
            .activity(
                self.owner,
                WorkScope {
                    parent: WorkParent::Project(project),
                    item_id: plan.b,
                },
                PaginationOptions::default(),
            )
            .await?;
        assert_eq!(
            history.items.last().expect("mixed edit").changed_fields,
            ["start", "customFields"]
        );
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 1);
        Ok(())
    }

    async fn check_mixed_rollback(
        &self,
        plan: Plan,
        end: Uuid,
        dates: RoadmapEdit,
    ) -> DomainResult<()> {
        let project = plan.project;
        let task = self
            .work
            .get(self.owner, WorkParent::Project(project), plan.b)
            .await?;
        assert_eq!(
            task.fields().details.schedule,
            Schedule::new(dates.start, dates.end)?
        );
        assert_eq!(
            self.fields.value(self.owner, project, plan.b, end).await?,
            (2, None)
        );
        Ok(())
    }
}
