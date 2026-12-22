use jiff::{Timestamp, civil::date};
use milestones_core::{
    DomainResult, Edit, FieldChange, FieldType, FieldValue, NewField, PaginationOptions,
    RoadmapEdit, RoadmapTask, Schedule, TaskStatus, ViewChange, ViewFilter, ViewPatch, WipLane,
    WipLimit, WorkParent, WorkScope,
};
use uuid::Uuid;

use crate::common::TestResult;
use crate::{Plan, Store, done};

fn range(task_id: Uuid, task_revision: i64) -> RoadmapEdit {
    RoadmapEdit {
        task_id,
        task_revision,
        start: Some(date(2028, 2, 20)),
        end: Some(date(2028, 2, 29)),
    }
}

fn date_filter(source: String) -> ViewChange {
    ViewChange::update(ViewPatch {
        filter: Some(source),
        ..ViewPatch::default()
    })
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

    pub(super) async fn date_filters(&self) -> TestResult {
        let plan = self.plan().await?;
        let Plan {
            project,
            table,
            board,
            a,
            b,
            c,
            ..
        } = plan;
        let field = self.date_field(project, "Target").await?;
        let day = date(2028, 2, 29);
        for (task, value) in [(a, day), (b, date(2028, 3, 1))] {
            self.fields
                .set_value(
                    project,
                    field,
                    1,
                    self.edit(task, 1),
                    Some(&FieldValue::Date(value)),
                )
                .await?;
        }
        let saved = format!("date.{field}:>=@today");
        self.views
            .change(project, self.edit(table, 1), date_filter(saved))
            .await?;
        let (_, page) = self
            .views
            .tasks(
                self.owner,
                project,
                table,
                ViewFilter::Saved {
                    today: day,
                    account: Uuid::nil(),
                },
                PaginationOptions {
                    limit: 1,
                    offset: 1,
                },
            )
            .await?;
        assert_eq!((page.total, page.items[0].id()), (2, b));

        for (query, items) in [
            (format!("date.{field}:<=@today"), vec![a]),
            (format!("date.{field}:@today,@today+1d"), vec![a, b]),
            (format!("-date.{field}:<@today+1d"), vec![b, c]),
            (format!("has:date.{field}"), vec![a, b]),
            (format!("no:date.{field}"), vec![c]),
        ] {
            assert_eq!(
                self.filtered(plan, &query, 10, 0).await?,
                (items.len() as u64, items),
                "{query}",
            );
        }

        let limit = WipLimit {
            lane: WipLane::Status(TaskStatus::Todo),
            max_items: 1,
        };
        self.views
            .replace_wip(project, self.edit(board, 1), vec![limit])
            .await?;
        let only_a = ViewFilter::parse(Some(&format!("date.{field}:<=@today")), day, Uuid::nil())?;
        assert_eq!(
            self.views
                .wip_status(self.owner, project, board, only_a)
                .await?,
            (2, vec![(limit, 1)]),
        );
        self.check_date_filter_scope(plan, field, day).await?;
        self.check_date_filter_deletion(plan, field).await
    }

    async fn check_date_filter_scope(
        &self,
        plan: Plan,
        field: Uuid,
        day: jiff::civil::Date,
    ) -> TestResult {
        let other = self.plan().await?;
        let outside = self.date_field(other.project, "Foreign target").await?;
        let wrong = self.make_field(plan.project, FieldType::Number).await?.id();
        for source in [
            format!("date.{outside}:@today"),
            format!("date.{wrong}:@today"),
            format!("date.{}:@today", Uuid::now_v7()),
            format!("number.{field}:0"),
        ] {
            let error = self
                .views
                .change(
                    plan.project,
                    self.edit(plan.table, 2),
                    date_filter(source.clone()),
                )
                .await
                .unwrap_err();
            assert_eq!(error.code(), "VALIDATION_ERROR");
            let filter = ViewFilter::parse(Some(&source), day, Uuid::nil())?;
            assert_eq!(
                self.views
                    .wip_status(self.owner, plan.project, plan.board, filter)
                    .await
                    .unwrap_err()
                    .code(),
                "VALIDATION_ERROR",
            );
        }
        Ok(())
    }

    async fn check_date_filter_deletion(&self, plan: Plan, field: Uuid) -> TestResult {
        let Plan { project, table, .. } = plan;
        for (revision, source) in [
            (
                2,
                format!("HAS:DATE.{}", field.to_string().to_ascii_uppercase()),
            ),
            (3, format!("label:\"date.{field}\"")),
        ] {
            assert_eq!(
                self.fields
                    .change(
                        project,
                        self.edit(field, 1),
                        FieldChange::Delete { task_count: 2 }
                    )
                    .await
                    .unwrap_err()
                    .code(),
                "FIELD_IN_USE",
            );
            self.views
                .change(project, self.edit(table, revision), date_filter(source))
                .await?;
        }
        self.fields
            .change(
                project,
                self.edit(field, 1),
                FieldChange::Delete { task_count: 2 },
            )
            .await?;
        assert_eq!(
            self.views
                .change(
                    project,
                    self.edit(table, 4),
                    date_filter(format!("no:date.{field}"))
                )
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR",
        );
        Ok(())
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
                ViewChange::update(ViewPatch {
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
        self.custom_roadmap_page(plan, edit, dates, start).await?;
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

    async fn custom_roadmap_page(
        &self,
        plan: Plan,
        edit: Edit,
        dates: RoadmapEdit,
        field: Uuid,
    ) -> DomainResult<()> {
        let day = date(2028, 2, 29);
        let filter = ViewFilter::parse(Some(&format!("has:date.{field}")), day, Uuid::nil())?;
        let page = PaginationOptions {
            limit: 1,
            offset: 0,
        };
        let (revision, result) = self
            .views
            .roadmap_tasks(self.owner, plan.project, plan.roadmap, filter, page)
            .await?;
        assert_eq!((revision, result.total), (edit.expected_revision, 1));
        let item = &result.items[0];
        assert_eq!(
            (item.task.id(), item.start, item.end),
            (plan.a, dates.start, dates.end)
        );
        assert_eq!(item.task.fields().details.schedule, Schedule::default());

        let page = PaginationOptions {
            limit: 1,
            offset: 1,
        };
        let (revision, result) = self
            .views
            .roadmap_tasks(
                self.owner,
                plan.project,
                plan.roadmap,
                ViewFilter::Saved {
                    today: day,
                    account: Uuid::nil(),
                },
                page,
            )
            .await?;
        let (ordinary_revision, ordinary) = self
            .views
            .tasks(
                self.owner,
                plan.project,
                plan.roadmap,
                ViewFilter::Saved {
                    today: day,
                    account: Uuid::nil(),
                },
                page,
            )
            .await?;
        assert_eq!(
            (revision, result.total),
            (ordinary_revision, ordinary.total)
        );
        assert_eq!(result.items[0].task, ordinary.items[0]);
        assert_eq!((result.items[0].start, result.items[0].end), (None, None));
        for (owner, view, code) in [
            (self.other, plan.roadmap, "ENTITY_NOT_FOUND"),
            (self.owner, plan.table, "ROADMAP_REQUIRED"),
        ] {
            assert_eq!(
                self.views
                    .roadmap_tasks(
                        owner,
                        plan.project,
                        view,
                        ViewFilter::Saved {
                            today: day,
                            account: Uuid::nil()
                        },
                        page
                    )
                    .await
                    .unwrap_err()
                    .code(),
                code
            );
        }
        Ok(())
    }

    async fn roadmap_item(&self, plan: Plan, task_id: Uuid) -> DomainResult<RoadmapTask> {
        let (_, page) = self
            .views
            .roadmap_tasks(
                self.owner,
                plan.project,
                plan.roadmap,
                ViewFilter::Saved {
                    today: date(2028, 2, 29),
                    account: Uuid::nil(),
                },
                PaginationOptions::default(),
            )
            .await?;
        Ok(page
            .items
            .into_iter()
            .find(|row| row.task.id() == task_id)
            .expect("visible Roadmap task"))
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
                1,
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
        let read = self.roadmap_item(plan, plan.c).await?;
        assert_eq!((read.start, read.end), (point.start, point.start));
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
        let read = self.roadmap_item(plan, plan.b).await?;
        assert_eq!((read.start, read.end), (dates.start, dates.end));
        let edit = self.date_sources(plan, 4, None, Some(end)).await?;
        let read = self.roadmap_item(plan, plan.b).await?;
        assert_eq!((read.start, read.end), (dates.start, None));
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
        self.check_mixed_save(plan, end, dates, mixed).await?;
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 1);
        Ok(())
    }

    async fn check_mixed_save(
        &self,
        plan: Plan,
        end: Uuid,
        dates: RoadmapEdit,
        mixed: RoadmapEdit,
    ) -> DomainResult<()> {
        let project = plan.project;
        let read = self.roadmap_item(plan, plan.b).await?;
        assert_eq!((read.start, read.end), (mixed.start, mixed.end));
        let task = self
            .work
            .get(self.owner, WorkParent::Project(project), plan.b)
            .await?;
        assert_eq!(
            task.fields().details.schedule,
            Schedule::new(mixed.start, dates.end)?
        );
        assert_eq!(read.task, task);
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
