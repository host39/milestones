use jiff::civil::date;
use milestones_core::{
    DomainResult, PaginationOptions, Schedule,
    SortDirection::{Asc, Desc},
    TaskDetails, TaskMove, TaskSort,
    TaskSortField::{Due, Priority, Start, Status, Title},
    TaskStatus, ViewChange, ViewFilter, ViewPatch, ViewSort, WorkFields, WorkParent, WorkPatch,
};
use uuid::Uuid;

use crate::{Plan, Store, movement};

fn setting(levels: Vec<TaskSort>) -> DomainResult<ViewChange> {
    Ok(ViewChange::update(ViewPatch {
        sort: Some(ViewSort::new(levels)?),
        ..ViewPatch::default()
    }))
}

impl Store {
    async fn sort_titles(&self, plan: Plan) -> DomainResult<Uuid> {
        let parent = WorkParent::Project(plan.project);
        for (id, title) in [(plan.a, "Étage"), (plan.b, "ETAGE"), (plan.c, "Alpha")] {
            let current = self.work.get(self.owner, parent, id).await?;
            self.work
                .update(
                    parent,
                    self.edit(id, current.record().revision()),
                    WorkPatch {
                        title: Some(title.into()),
                        ..WorkPatch::default()
                    },
                )
                .await?;
        }
        let current = self.projects.get(self.owner, plan.project).await?;
        let added = self
            .work
            .create(
                parent,
                self.edit(plan.project, current.record().revision()),
                None,
                WorkFields {
                    title: "E\u{301}tage".into(),
                    details: TaskDetails {
                        schedule: Schedule::new(None, Some(date(2028, 2, 26)))?,
                        ..TaskDetails::default()
                    },
                    order: 20,
                },
            )
            .await?;
        Ok(added.id())
    }

    pub(super) async fn sorts(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        self.table(plan).await?;
        self.prepare_filters(plan).await?;
        let d = self.sort_titles(plan).await?;
        let Plan {
            table,
            project,
            a,
            b,
            c,
            ..
        } = plan;
        let before = self.projects.get(self.owner, project).await?;
        let mut revision = 2;
        for (field, direction, expected) in [
            (Title, Asc, [c, a, b, d]),
            (Title, Desc, [a, b, d, c]),
            (Status, Asc, [a, d, c, b]),
            (Status, Desc, [b, c, a, d]),
            (Priority, Asc, [b, d, a, c]),
            (Priority, Desc, [c, a, d, b]),
            (Start, Asc, [a, c, b, d]),
            (Start, Desc, [c, a, b, d]),
            (Due, Asc, [d, a, c, b]),
            (Due, Desc, [c, a, d, b]),
        ] {
            let change = setting(vec![TaskSort { field, direction }])?;
            self.views
                .change(project, self.edit(table, revision), change)
                .await?;
            revision += 1;
            assert_eq!(
                self.ordered(project, table, revision).await?,
                expected,
                "{field:?} {direction:?}"
            );
        }
        let levels = vec![
            TaskSort {
                field: Title,
                direction: Asc,
            },
            TaskSort {
                field: Priority,
                direction: Desc,
            },
        ];
        let sorted = self
            .views
            .change(project, self.edit(table, revision), setting(levels)?)
            .await?;
        revision += 1;
        assert_eq!(self.views.get(self.owner, project, table).await?, sorted);
        assert_eq!(self.ordered(project, table, revision).await?, [c, a, d, b]);
        self.sorted_pages(plan, revision, d).await?;
        self.reject_moves(plan, revision, d).await?;
        self.views
            .change(project, self.edit(table, revision), setting(vec![])?)
            .await?;
        assert_eq!(
            self.ordered(project, table, revision + 1).await?,
            [a, c, b, d]
        );
        assert_eq!(self.projects.get(self.owner, project).await?, before);
        Ok(())
    }

    async fn sorted_pages(&self, plan: Plan, revision: i64, d: Uuid) -> DomainResult<()> {
        for (offset, expected) in [(0, vec![plan.c, plan.a]), (2, vec![d]), (4, vec![])] {
            let filter = ViewFilter::parse(Some("is:open"), date(2028, 2, 29), Uuid::nil())?;
            let (observed, page) = self
                .views
                .tasks(
                    self.owner,
                    plan.project,
                    plan.table,
                    filter,
                    PaginationOptions { limit: 2, offset },
                )
                .await?;
            assert_eq!(observed, revision);
            assert_eq!(page.total, 3);
            assert_eq!(
                page.items.iter().map(|row| row.id()).collect::<Vec<_>>(),
                expected
            );
        }
        Ok(())
    }

    async fn reject_moves(&self, plan: Plan, revision: i64, d: Uuid) -> DomainResult<()> {
        let Plan {
            project,
            board,
            table,
            a,
            b,
            c,
            ..
        } = plan;
        let criteria = setting(vec![TaskSort {
            field: Title,
            direction: Asc,
        }])?;
        self.views
            .change(project, self.edit(board, 1), criteria)
            .await?;
        assert_eq!(
            self.ordered(project, board, 2).await?,
            [c, a, b.min(d), b.max(d)]
        );
        let parent = WorkParent::Project(project);
        let task = self.work.get(self.owner, parent, a).await?;
        let change = TaskMove {
            task_revision: task.record().revision(),
            ..movement(a, Some(c), Some(b))
        };
        let lane = TaskMove {
            task_revision: change.task_revision,
            status: Some(TaskStatus::Done),
            ..movement(a, Some(b), None)
        };
        for (edit, input, code) in [
            (self.edit(table, revision - 1), change, "STALE_REVISION"),
            (self.edit(table, revision), change, "VIEW_SORTED"),
            (self.edit(board, 2), lane, "VIEW_SORTED"),
        ] {
            let result = self.views.move_task(project, edit, input).await;
            assert_eq!(result.unwrap_err().code(), code);
        }
        assert_eq!(self.work.get(self.owner, parent, a).await?, task);
        Ok(())
    }
}
