use jiff::civil::date;
use milestones_core::{
    BoxError, DomainResult, PaginationOptions, Priority, ProjectPatch, TaskFilter, TaskFilterError,
    TaskStatus, WorkFields, WorkParent, WorkPatch,
};
use uuid::Uuid;

use crate::common::TestResult;
use crate::{Plan, Store};

fn parse(query: &str) -> Result<TaskFilter, TaskFilterError> {
    TaskFilter::parse(query, date(2028, 2, 29))
}

impl Store {
    async fn prepare_filters(&self, plan: Plan) -> DomainResult<()> {
        let parent = WorkParent::Project(plan.project);
        let deleted = self.add(plan.project, 4, 40).await?;
        self.work.delete(parent, self.edit(deleted, 1)).await?;
        for (id, status, priority, start, end) in [
            (
                plan.a,
                TaskStatus::Todo,
                Priority::High,
                Some(date(2028, 2, 27)),
                Some(date(2028, 2, 28)),
            ),
            (plan.b, TaskStatus::Done, Priority::Low, None, None),
            (
                plan.c,
                TaskStatus::InProgress,
                Priority::Urgent,
                Some(date(2028, 2, 29)),
                Some(date(2028, 3, 1)),
            ),
        ] {
            self.work
                .update(
                    parent,
                    self.edit(id, 1),
                    WorkPatch {
                        status: Some(status),
                        priority: Some(priority),
                        start: Some(start),
                        end: Some(end),
                        ..WorkPatch::default()
                    },
                )
                .await?;
        }
        self.work
            .create(
                WorkParent::Task {
                    project_id: plan.project,
                    task_id: plan.b,
                },
                self.edit(plan.b, 2),
                None,
                WorkFields {
                    title: "Hidden leaf".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        Ok(())
    }

    async fn filtered(
        &self,
        plan: Plan,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> Result<(u64, Vec<Uuid>), BoxError> {
        let filter = parse(query)?;
        let (revision, page) = self
            .views
            .tasks(
                self.owner,
                plan.project,
                plan.table,
                &filter,
                PaginationOptions { limit, offset },
            )
            .await?;
        assert_eq!(revision, 2);
        Ok((
            page.total,
            page.items.iter().map(|task| task.id()).collect(),
        ))
    }

    async fn check_predicates(&self, plan: Plan) -> TestResult {
        let Plan { a, b, c, .. } = plan;
        for (filter, expected) in [
            ("  ", vec![a, c, b]),
            ("is:open priority:urgent,high", vec![a, c]),
            ("is:done no:start", vec![b]),
            ("-status:todo,\"In Progress\"", vec![b]),
            ("-priority:urgent,low", vec![a]),
            ("status:todo,done priority:low", vec![b]),
            ("has:start has:due", vec![a, c]),
            ("start:>=@today", vec![c]),
            ("start:>@today", vec![]),
            ("start:@today", vec![c]),
            ("due:<@today", vec![a]),
            ("due:<=@today-1d", vec![a]),
            ("due:>@today", vec![c]),
            ("due:2028-02-28,@today+1d", vec![a, c]),
            ("-due:<@today", vec![c, b]),
            ("-start:>=@today", vec![a, b]),
            ("-no:due", vec![a, c]),
            ("no:due status:todo", vec![]),
        ] {
            let (total, ids) = self.filtered(plan, filter, 100, 0).await?;
            assert_eq!(total, expected.len() as u64, "{filter}");
            assert_eq!(ids, expected, "{filter}");
        }
        Ok(())
    }

    async fn check_pages(&self, plan: Plan) -> TestResult {
        let query = "status:inProgress,done";
        let filter = parse(query)?;
        let hidden = self
            .views
            .tasks(
                self.other,
                plan.project,
                plan.table,
                &filter,
                PaginationOptions::default(),
            )
            .await;
        assert_eq!(hidden.unwrap_err().code(), "ENTITY_NOT_FOUND");
        assert_eq!(self.filtered(plan, query, 1, 0).await?, (2, vec![plan.c]));
        assert_eq!(self.filtered(plan, query, 1, 1).await?, (2, vec![plan.b]));
        assert_eq!(self.filtered(plan, query, 1, 2).await?, (2, vec![]));
        Ok(())
    }

    pub(crate) async fn filters(&self) -> TestResult {
        let plan = self.plan().await?;
        self.table(plan).await?;
        self.prepare_filters(plan).await?;
        self.check_predicates(plan).await?;
        self.check_pages(plan).await?;
        let current = self.projects.get(self.owner, plan.project).await?;
        self.projects
            .update(
                self.edit(plan.project, current.record().revision()),
                ProjectPatch {
                    archived: Some(true),
                    ..ProjectPatch::default()
                },
            )
            .await?;
        assert_eq!(
            self.filtered(plan, "-due:<@today", 1, 1).await?,
            (2, vec![plan.b])
        );
        Ok(())
    }
}
