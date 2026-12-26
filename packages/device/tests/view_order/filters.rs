use jiff::civil::date;
use milestones_core::{
    DomainResult, Edit, Estimate, PaginationOptions, Priority, ProjectPatch, TaskFilter, TaskMove,
    TaskStatus, ViewChange, ViewFilter, ViewPatch, WorkFields, WorkParent, WorkPatch,
};
use uuid::Uuid;

use crate::{Plan, Store, movement};

fn parse(query: &str, reader: Uuid) -> DomainResult<ViewFilter> {
    ViewFilter::parse(Some(query), date(2028, 2, 29), reader)
}

fn setting(source: &str) -> ViewChange {
    ViewChange::update(ViewPatch {
        filter: Some(source.into()),
        ..ViewPatch::default()
    })
}

impl Store {
    pub(super) async fn prepare_filters(&self, plan: Plan) -> DomainResult<()> {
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

    pub(super) async fn filtered(
        &self,
        plan: Plan,
        query: &str,
        limit: u32,
        offset: u32,
    ) -> DomainResult<(u64, Vec<Uuid>)> {
        let filter = parse(query, self.owner)?;
        let (revision, page) = self
            .views
            .tasks(
                self.owner,
                plan.project,
                plan.table,
                filter,
                PaginationOptions { limit, offset },
            )
            .await?;
        assert_eq!(revision, 2);
        Ok((
            page.total,
            page.items.iter().map(|task| task.id()).collect(),
        ))
    }

    pub(super) async fn siblings(
        &self,
        parent: WorkParent,
        source: &str,
        offset: u32,
    ) -> DomainResult<(u64, Vec<Uuid>)> {
        let filter = TaskFilter::parse(source, date(2028, 2, 29))?;
        let page = self
            .work
            .filtered(
                self.owner,
                parent,
                filter,
                PaginationOptions { limit: 1, offset },
            )
            .await?;
        Ok((
            page.total,
            page.items.iter().map(|item| item.id()).collect(),
        ))
    }

    async fn check_siblings(&self, plan: Plan) -> DomainResult<()> {
        let parent = WorkParent::Project(plan.project);
        let query = "status:inProgress,done";
        // Manual view rank puts C before B. The collection keeps project order.
        for (offset, ids) in [(0, vec![plan.b]), (1, vec![plan.c]), (2, vec![])] {
            assert_eq!(self.siblings(parent, query, offset).await?, (2, ids));
        }
        assert_eq!(
            self.siblings(parent, "no:due is:open", 0).await?,
            (0, vec![])
        );
        let children = |task_id| WorkParent::Task {
            project_id: plan.project,
            task_id,
        };
        let leaf = self
            .work
            .create(
                children(plan.a),
                self.edit(plan.a, 2),
                None,
                WorkFields {
                    title: "Another leaf".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        assert_eq!(
            self.siblings(children(plan.a), "is:open", 0).await?,
            (1, vec![leaf.id()])
        );
        assert_eq!(
            self.siblings(children(plan.c), "is:open", 0).await?,
            (0, vec![])
        );
        for target in [parent, children(plan.a)] {
            let hidden = self
                .work
                .filtered(
                    self.other,
                    target,
                    TaskFilter::parse(&format!("number.{}:0", Uuid::now_v7()), date(2028, 2, 29))?,
                    PaginationOptions::default(),
                )
                .await;
            assert_eq!(hidden.unwrap_err().code(), "ENTITY_NOT_FOUND");
        }
        let outside = self.plan().await?;
        let wrong = WorkParent::Task {
            project_id: outside.project,
            task_id: plan.a,
        };
        assert_eq!(
            self.siblings(wrong, "is:open", 0).await.unwrap_err().code(),
            "ENTITY_NOT_FOUND"
        );
        Ok(())
    }

    async fn check_predicates(&self, plan: Plan) -> DomainResult<()> {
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

    async fn check_pages(&self, plan: Plan) -> DomainResult<()> {
        let query = "status:inProgress,done";
        let filter = parse(query, self.owner)?;
        let hidden = self
            .views
            .tasks(
                self.other,
                plan.project,
                plan.table,
                filter,
                PaginationOptions::default(),
            )
            .await;
        assert_eq!(hidden.unwrap_err().code(), "ENTITY_NOT_FOUND");
        assert_eq!(self.filtered(plan, query, 1, 0).await?, (2, vec![plan.c]));
        assert_eq!(self.filtered(plan, query, 1, 1).await?, (2, vec![plan.b]));
        assert_eq!(self.filtered(plan, query, 1, 2).await?, (2, vec![]));
        Ok(())
    }

    pub(crate) async fn estimate_filters(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let Plan {
            project,
            table,
            a,
            b,
            c,
            ..
        } = plan;
        for (id, points) in [(a, 0.0), (b, 3.5)] {
            self.work
                .update(
                    WorkParent::Project(project),
                    self.edit(id, 1),
                    WorkPatch {
                        estimate: Some(Some(Estimate::new(points)?)),
                        ..WorkPatch::default()
                    },
                )
                .await?;
        }
        self.views
            .change(project, self.edit(table, 1), setting("estimate:>3"))
            .await?;
        assert_eq!(self.ordered(project, table, 2).await?, [b]);
        for (filter, expected) in [
            ("estimate:0", vec![a]),
            ("estimate:=3.5", vec![b]),
            ("estimate:<3.5", vec![a]),
            ("estimate:<=3.5", vec![a, b]),
            ("estimate:>=3.5", vec![b]),
            ("estimate:0,>3", vec![a, b]),
            ("-estimate:0,>3", vec![c]),
            ("-estimate:>3", vec![a, c]),
            ("has:estimate", vec![a, b]),
            ("no:estimate", vec![c]),
            ("-no:estimate estimate:<=0", vec![a]),
        ] {
            let (total, ids) = self.filtered(plan, filter, 100, 0).await?;
            assert_eq!(total, expected.len() as u64, "{filter}");
            assert_eq!(ids, expected, "{filter}");
        }
        let long = format!("estimate:{}0", "1,".repeat(15));
        assert_eq!(
            self.siblings(WorkParent::Project(project), &long, 0)
                .await?,
            (1, vec![a])
        );
        assert_eq!(
            self.filtered(plan, &format!("-{long}"), 100, 0).await?,
            (2, vec![b, c])
        );
        assert_eq!(
            self.filtered(plan, "estimate:>=0", 1, 1).await?,
            (2, vec![b])
        );
        assert_eq!(self.ordered(project, table, 2).await?, [b]);
        Ok(())
    }

    pub(crate) async fn saved_filter(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        self.prepare_filters(plan).await?;
        let Plan {
            project, table, a, ..
        } = plan;
        let edit = self.edit(table, 1);
        let before = self.projects.get(self.owner, project).await?;
        let source = "due:<=@today";
        let view = self.views.change(project, edit, setting(source)).await?;
        assert_eq!(self.projects.get(self.owner, project).await?, before);
        assert_eq!(view.filter(), source);
        assert_eq!(self.views.get(self.owner, project, table).await?, view);
        assert_eq!(self.ordered(project, table, 2).await?, [a]);
        self.check_saved_filter_overrides(plan).await?;
        let current = self.edit(table, 2);
        for (attempt, query, code) in [
            (edit, "", "STALE_REVISION"),
            (current, "due:now", "VALIDATION_ERROR"),
            (
                Edit {
                    owner: self.other,
                    ..current
                },
                "",
                "ENTITY_NOT_FOUND",
            ),
        ] {
            let result = self.views.change(project, attempt, setting(query)).await;
            assert_eq!(result.unwrap_err().code(), code);
        }
        assert_eq!(
            self.views.change(project, current, setting(source)).await?,
            view
        );
        self.move_filtered(plan, current, source).await
    }

    async fn check_saved_filter_overrides(&self, plan: Plan) -> DomainResult<()> {
        let Plan {
            project,
            table,
            board,
            a,
            b,
            c,
            ..
        } = plan;
        assert_eq!(self.ordered(project, board, 1).await?, [a, b, c]);
        let (revision, tomorrow) = self
            .views
            .tasks(
                self.owner,
                project,
                table,
                ViewFilter::Saved {
                    today: date(2028, 3, 1),
                    account: Uuid::nil(),
                },
                PaginationOptions {
                    limit: 1,
                    offset: 1,
                },
            )
            .await?;
        assert_eq!(revision, 2);
        assert_eq!(tomorrow.total, 2);
        assert_eq!(tomorrow.items[0].id(), c);
        assert_eq!(self.filtered(plan, "is:done", 100, 0).await?, (1, vec![b]));
        assert_eq!(self.filtered(plan, "", 100, 0).await?, (3, vec![a, b, c]));
        Ok(())
    }

    async fn move_filtered(&self, plan: Plan, current: Edit, source: &str) -> DomainResult<()> {
        let Plan {
            project,
            table,
            a,
            b,
            c,
            ..
        } = plan;
        // The unfiltered order still includes b, so the start edge is not next to c.
        let invalid = TaskMove {
            task_revision: 2,
            ..movement(a, None, Some(c))
        };
        let result = self.views.move_task(project, current, invalid).await;
        assert_eq!(result.unwrap_err().code(), "STALE_REVISION");
        let valid = TaskMove {
            task_revision: 2,
            ..movement(c, None, Some(a))
        };
        let moved = self.views.move_task(project, current, valid).await?;
        assert_eq!(moved.filter(), source);
        assert_eq!(self.ordered(project, table, 3).await?, [a]);
        let cleared = self
            .views
            .change(project, self.edit(table, 3), setting(""))
            .await?;
        assert_eq!(cleared.filter(), "");
        assert_eq!(self.ordered(project, table, 4).await?, [c, a, b]);
        Ok(())
    }

    pub(crate) async fn filters(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        self.table(plan).await?;
        self.prepare_filters(plan).await?;
        self.check_predicates(plan).await?;
        self.check_pages(plan).await?;
        self.check_siblings(plan).await?;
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
            self.siblings(WorkParent::Project(plan.project), "-due:<@today", 1)
                .await?,
            (2, vec![plan.c])
        );
        assert_eq!(
            self.filtered(plan, "-due:<@today", 1, 1).await?,
            (2, vec![plan.b])
        );
        Ok(())
    }
}
