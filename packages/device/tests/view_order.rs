#[path = "view_order/aggregates.rs"]
mod aggregates;
#[path = "view_order/associations.rs"]
mod associations;
#[path = "view_order/columns.rs"]
mod columns;
#[path = "view_order/dates.rs"]
mod dates;
#[path = "view_order/filters.rs"]
mod filters;
#[path = "view_order/iterations.rs"]
mod iterations;
#[path = "view_order/numbers.rs"]
mod numbers;
#[path = "view_order/sort.rs"]
mod sort;
#[path = "view_order/values.rs"]
mod values;
#[path = "view_order/wip.rs"]
mod wip;

use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    ChangeRepository, DomainResult, Edit, FieldService, GoalService, LabelService,
    PaginationOptions, ProjectFields, ProjectPatch, ProjectService, ProjectStatus, Record,
    TaskMove, TaskStatus, ViewFilter, ViewService, WorkFields, WorkParent, WorkScope, WorkService,
};
use milestones_device::Store as Device;
use milestones_device::rows::{FieldRow, ProjectRow, WorkRow};
use uuid::Uuid;

struct Store {
    goals: Arc<GoalService>,
    fields: FieldService,
    changes: Device,
    labels: LabelService,
    projects: ProjectService,
    views: ViewService,
    work: WorkService,
    owner: Uuid,
    other: Uuid,
}

#[derive(Clone, Copy)]
struct Plan {
    project: Uuid,
    table: Uuid,
    board: Uuid,
    roadmap: Uuid,
    a: Uuid,
    b: Uuid,
    c: Uuid,
}

fn movement(task_id: Uuid, previous_id: Option<Uuid>, next_id: Option<Uuid>) -> TaskMove {
    TaskMove {
        task_id,
        task_revision: 1,
        previous_id,
        next_id,
        status: None,
    }
}

fn done(task_id: Uuid, previous_id: Option<Uuid>) -> TaskMove {
    TaskMove {
        status: Some(TaskStatus::Done),
        ..movement(task_id, previous_id, None)
    }
}

impl Store {
    fn edit(&self, id: Uuid, expected_revision: i64) -> Edit {
        Edit {
            owner: self.owner,
            actor: self.owner,
            id,
            expected_revision,
            at: Timestamp::UNIX_EPOCH,
        }
    }

    async fn add(&self, project: Uuid, revision: i64, order: u32) -> DomainResult<Uuid> {
        let task = self
            .work
            .create(
                WorkParent::Project(project),
                self.edit(project, revision),
                None,
                WorkFields {
                    title: format!("Task {order}"),
                    order,
                    ..WorkFields::default()
                },
            )
            .await?;
        Ok(task.id())
    }

    async fn plan(&self) -> DomainResult<Plan> {
        let project = self
            .projects
            .create(
                self.owner,
                None,
                Timestamp::UNIX_EPOCH,
                None,
                ProjectFields {
                    title: "Training".into(),
                    ..ProjectFields::default()
                },
            )
            .await?
            .id();
        let views = self
            .views
            .list(self.owner, project, PaginationOptions::default())
            .await?
            .items;
        Ok(Plan {
            project,
            table: views[0].id(),
            board: views[1].id(),
            roadmap: views[2].id(),
            a: self.add(project, 1, 10).await?,
            b: self.add(project, 2, 20).await?,
            c: self.add(project, 3, 30).await?,
        })
    }

    async fn ordered(&self, project: Uuid, view: Uuid, revision: i64) -> DomainResult<Vec<Uuid>> {
        let (observed, page) = self
            .views
            .tasks(
                self.owner,
                project,
                view,
                ViewFilter::Saved {
                    today: date(2028, 2, 29),
                    account: self.owner,
                },
                PaginationOptions::default(),
            )
            .await?;
        assert_eq!(observed, revision);
        assert_eq!(page.total, page.items.len() as u64);
        Ok(page.items.iter().map(|task| task.id()).collect())
    }

    async fn table(&self, plan: Plan) -> DomainResult<()> {
        let Plan {
            project,
            table,
            board,
            a,
            b,
            c,
            ..
        } = plan;
        let before = self.projects.get(self.owner, project).await?;
        let change = movement(c, Some(a), Some(b));
        let first = self.edit(table, 1);
        let second = self.edit(table, 2);
        let moved = self.views.move_task(project, first, change).await?;
        assert_eq!(moved.record().revision(), 2);
        assert_eq!(self.ordered(project, table, 2).await?, [a, c, b]);
        assert_eq!(self.ordered(project, board, 1).await?, [a, b, c]);
        assert_eq!(self.views.move_task(project, second, change).await?, moved);
        assert_eq!(
            self.views
                .move_task(project, first, change)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        let parent = WorkParent::Project(project);
        let task = self.work.get(self.owner, parent, c).await?;
        assert_eq!(task.record().revision(), 1);
        assert_eq!(task.fields().order, 30);
        let scope = WorkScope { parent, item_id: c };
        assert_eq!(
            self.work
                .activity(self.owner, scope, PaginationOptions::default())
                .await?
                .total,
            1
        );
        assert_eq!(self.projects.get(self.owner, project).await?, before);
        Ok(())
    }

    async fn exhausted_gap(&self, plan: Plan) -> DomainResult<()> {
        let Plan {
            project,
            table,
            a,
            b,
            c,
            ..
        } = plan;
        self.views
            .move_task(project, self.edit(table, 2), movement(b, Some(a), Some(c)))
            .await?;
        assert_eq!(self.ordered(project, table, 3).await?, [a, b, c]);
        let (revision, page) = self
            .views
            .tasks(
                self.owner,
                project,
                table,
                ViewFilter::Saved {
                    today: date(2028, 2, 29),
                    account: Uuid::nil(),
                },
                PaginationOptions {
                    limit: 1,
                    offset: 1,
                },
            )
            .await?;
        assert_eq!(revision, 3);
        assert_eq!(page.total, 3);
        assert_eq!(page.items[0].id(), b);
        let added = self.add(project, 4, 0).await?;
        let stale = movement(b, Some(c), None);
        assert_eq!(
            self.views
                .move_task(project, self.edit(table, 3), stale)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        assert_eq!(self.ordered(project, table, 3).await?, [a, b, c, added]);
        Ok(())
    }

    async fn board(&self) -> DomainResult<()> {
        let Plan {
            project,
            board,
            a,
            b,
            c,
            ..
        } = self.plan().await?;
        let reorder = movement(a, Some(b), Some(c));
        self.views
            .move_task(project, self.edit(board, 1), reorder)
            .await?;
        assert_eq!(self.ordered(project, board, 2).await?, [b, a, c]);
        self.views
            .move_task(project, self.edit(board, 2), done(c, None))
            .await?;
        let stale = movement(a, Some(b), Some(c));
        assert_eq!(
            self.views
                .move_task(project, self.edit(board, 3), stale)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        self.views
            .move_task(project, self.edit(board, 3), done(a, Some(c)))
            .await?;
        self.views
            .move_task(project, self.edit(board, 4), done(b, Some(a)))
            .await?;
        let completed = self.projects.get(self.owner, project).await?;
        assert_eq!(completed.status(), ProjectStatus::Completed);
        assert_eq!(completed.record().revision(), 7);
        assert_eq!(self.ordered(project, board, 5).await?, [c, a, b]);
        let scope = WorkScope {
            parent: WorkParent::Project(project),
            item_id: a,
        };
        let history = self
            .work
            .activity(self.owner, scope, PaginationOptions::default())
            .await?;
        assert_eq!(history.total, 2);
        assert_eq!(history.items[1].changed_fields, ["status"]);
        self.reopen(project, board, c).await
    }

    async fn reopen(&self, project: Uuid, board: Uuid, c: Uuid) -> DomainResult<()> {
        let reopen = TaskMove {
            status: Some(TaskStatus::InProgress),
            ..movement(c, None, None)
        };
        assert_eq!(
            self.views
                .move_task(project, self.edit(board, 5), reopen)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        self.views
            .move_task(
                project,
                self.edit(board, 5),
                TaskMove {
                    task_revision: 2,
                    ..reopen
                },
            )
            .await?;
        let reopened = self.projects.get(self.owner, project).await?;
        assert_eq!(reopened.status(), ProjectStatus::InProgress);
        assert_eq!(reopened.record().revision(), 8);
        Ok(())
    }

    async fn scope(&self) -> DomainResult<()> {
        let Plan {
            project,
            board,
            table,
            roadmap,
            a,
            b,
            c,
        } = self.plan().await?;
        let other = self.plan().await?;
        let move_c = movement(c, Some(a), Some(b));
        let edit = self.edit(table, 1);
        let foreign = Edit {
            owner: self.other,
            ..edit
        };
        for (target, edit, change, code) in [
            (project, foreign, move_c, "ENTITY_NOT_FOUND"),
            (other.project, edit, move_c, "ENTITY_NOT_FOUND"),
            (
                project,
                edit,
                movement(other.c, Some(a), Some(b)),
                "ENTITY_NOT_FOUND",
            ),
            (
                project,
                edit,
                movement(c, Some(other.a), Some(b)),
                "STALE_REVISION",
            ),
            (project, edit, done(c, None), "VALIDATION_ERROR"),
            (project, self.edit(roadmap, 1), move_c, "VIEW_LAYOUT"),
        ] {
            assert_eq!(
                self.views
                    .move_task(target, edit, change)
                    .await
                    .unwrap_err()
                    .code(),
                code
            );
        }
        assert_eq!(
            self.views
                .tasks(
                    self.other,
                    project,
                    board,
                    ViewFilter::Saved {
                        today: date(2028, 2, 29),
                        account: Uuid::nil()
                    },
                    PaginationOptions::default()
                )
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
        self.projects
            .update(
                self.edit(project, 4),
                ProjectPatch {
                    archived: Some(true),
                    ..ProjectPatch::default()
                },
            )
            .await?;
        assert_eq!(
            self.views
                .move_task(project, edit, move_c)
                .await
                .unwrap_err()
                .code(),
            "PROJECT_ARCHIVED"
        );
        assert_eq!(self.ordered(project, table, 1).await?, [a, b, c]);
        Ok(())
    }

    async fn leaves(&self) -> DomainResult<()> {
        let Plan {
            project,
            table,
            a,
            b,
            c,
            ..
        } = self.plan().await?;
        let parent = WorkParent::Task {
            project_id: project,
            task_id: b,
        };
        let child = self
            .work
            .create(
                parent,
                self.edit(b, 1),
                None,
                WorkFields {
                    title: "Child".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        let edit = self.edit(table, 1);
        let leaf = movement(child.id(), Some(a), Some(b));
        assert_eq!(
            self.views
                .move_task(project, edit, leaf)
                .await
                .unwrap_err()
                .code(),
            "ENTITY_NOT_FOUND"
        );
        let anchor = movement(c, Some(a), Some(child.id()));
        assert_eq!(
            self.views
                .move_task(project, edit, anchor)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        assert_eq!(self.ordered(project, table, 1).await?, [a, b, c]);
        Ok(())
    }

    async fn race(&self) -> DomainResult<()> {
        let Plan {
            project,
            table,
            a,
            b,
            c,
            ..
        } = self.plan().await?;
        let edit = self.edit(table, 1);
        let (left, right) = tokio::join!(
            self.views
                .move_task(project, edit, movement(a, Some(b), Some(c))),
            self.views
                .move_task(project, edit, movement(c, Some(a), Some(b)))
        );
        let (expected, error) = match (left, right) {
            (Ok(_), Err(error)) => ([b, a, c], error),
            (Err(error), Ok(_)) => ([a, c, b], error),
            result => panic!("expected a single winner, got {result:?}"),
        };
        assert_eq!(error.code(), "STALE_REVISION");
        assert_eq!(self.ordered(project, table, 2).await?, expected);
        Ok(())
    }

    async fn rollback(&self, plan: Plan) -> DomainResult<()> {
        let Plan {
            project,
            board,
            a,
            b,
            c,
            ..
        } = plan;
        let result = self
            .views
            .move_task(project, self.edit(board, 1), done(c, None))
            .await;
        assert_eq!(result.unwrap_err().code(), "REVISION_LIMIT");
        assert_eq!(self.ordered(project, board, 1).await?, [a, b, c]);
        let task = self
            .work
            .get(self.owner, WorkParent::Project(project), c)
            .await?;
        assert_eq!(task.status(), TaskStatus::Todo);
        assert_eq!(task.record().revision(), 1);
        Ok(())
    }
}

#[tokio::test]
async fn task_order() -> DomainResult<()> {
    let device = Device::default();
    let (owner, other) = (Uuid::now_v7(), Uuid::now_v7());
    let goals = Arc::new(GoalService::new(Arc::new(device.clone())));
    let store = Store {
        projects: ProjectService::new(Arc::new(device.clone()), Arc::clone(&goals)),
        goals,
        fields: FieldService::new(Arc::new(device.clone())),
        changes: device.clone(),
        labels: LabelService::new(Arc::new(device.clone())),
        work: WorkService::new(Arc::new(device.clone())),
        views: ViewService::new(Arc::new(device.clone())),
        owner,
        other,
    };
    let plan = store.plan().await?;
    store.table(plan).await?;
    for (id, rank) in [(plan.a, 10), (plan.c, 11), (plan.b, 12)] {
        let changes = device.content("work", id)?.expect("seeded work");
        let mut row: WorkRow = serde_json::from_slice(&changes.bytes).expect("fixture work");
        row.ranks.insert(plan.table, rank);
        let bytes = serde_json::to_vec(&row).expect("fixture work");
        device.load([("work", id, Some(bytes.as_slice()))])?;
    }
    store.exhausted_gap(plan).await?;
    store.board().await?;
    store.column_moves().await?;
    let (board, field, retired) = store.board_read().await?;
    // Retire the option while preserving its historical assignment.
    let record = device.content("field", field)?.expect("seeded field");
    let mut row: FieldRow = serde_json::from_slice(&record.bytes).expect("fixture field");
    let index = row
        .options
        .iter()
        .position(|option| option.id == retired)
        .expect("option");
    row.retired.push(row.options.remove(index));
    let bytes = serde_json::to_vec(&row).expect("fixture field");
    device.load([("field", field, Some(bytes.as_slice()))])?;
    store.board_retired_option(board, retired).await?;
    store.display_values().await?;
    store.visibility_race().await?;
    store.wip_counts().await?;
    store.iteration_limits().await?;
    store.roadmap_dates().await?;
    store.scope().await?;
    store.leaves().await?;
    store.race().await?;
    store.filters().await?;
    store.estimate_filters().await?;
    store.aggregates().await?;
    store.number_filters().await?;
    store.date_filters().await?;
    store.iteration_filters().await?;
    store.associations().await?;
    store.saved_filter().await?;
    store.sorts().await?;
    let failed = store.plan().await?;
    let record = device
        .content("project", failed.project)?
        .expect("seeded project");
    let mut row: ProjectRow = serde_json::from_slice(&record.bytes).expect("fixture project");
    let old = row.header.record();
    let exhausted = Record::restore(
        old.owner(),
        old.id(),
        old.created_at(),
        old.updated_at(),
        i64::MAX,
        None,
    )?;
    row.header = row.header.with_record(exhausted);
    let bytes = serde_json::to_vec(&row).expect("fixture project");
    device.load([("project", failed.project, Some(bytes.as_slice()))])?;
    store.rollback(failed).await?;
    for id in [failed.a, failed.b, failed.c] {
        let record = device.content("work", id)?.expect("seeded work");
        let row: WorkRow = serde_json::from_slice(&record.bytes).expect("fixture work");
        assert!(!row.ranks.contains_key(&failed.board));
    }
    Ok(())
}
