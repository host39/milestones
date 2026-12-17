mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    AppLink, AppLinks, ChangeRepository, DomainResult, Edit, GoalService, LinkApp, LinkChange,
    PaginationOptions, ProjectFields, ProjectService, WorkFields, WorkParent, WorkPatch, WorkScope,
    WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgChangeRepository, PgGoalRepository, PgProjectRepository, PgWorkRepository,
    SqliteChangeRepository, SqliteGoalRepository, SqliteProjectRepository, SqliteWorkRepository,
};
use sqlx::PgPool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use uuid::Uuid;

use crate::common::{TestResult, owners};

fn edit(owner: Uuid, id: Uuid, expected_revision: i64) -> Edit {
    Edit {
        owner,
        id,
        expected_revision,
        at: Timestamp::UNIX_EPOCH,
    }
}

fn reference(app: LinkApp) -> AppLink {
    AppLink::new(app, "https://example.org/base".into(), "visit-1".into()).unwrap()
}

fn fields(title: &str) -> WorkFields {
    WorkFields {
        title: title.into(),
        ..Default::default()
    }
}

struct Store {
    owner: Uuid,
    other: Uuid,
    work: WorkService,
    projects: ProjectService,
    changes: Arc<dyn ChangeRepository>,
}

impl Store {
    async fn setup(&self) -> DomainResult<(WorkScope, WorkScope)> {
        let project = self
            .projects
            .create(
                self.owner,
                None,
                Timestamp::UNIX_EPOCH,
                None,
                ProjectFields {
                    title: "Health".into(),
                    ..Default::default()
                },
            )
            .await?
            .id();
        let parent = WorkParent::Project(project);
        let task = self
            .work
            .create(
                parent,
                edit(self.owner, project, 1),
                None,
                fields("Exercise"),
            )
            .await?;
        let leaf_parent = WorkParent::Task {
            project_id: project,
            task_id: task.id(),
        };
        let leaf = self
            .work
            .create(
                leaf_parent,
                edit(self.owner, task.id(), 1),
                None,
                fields("Run"),
            )
            .await?;
        Ok((
            WorkScope {
                parent,
                item_id: task.id(),
            },
            WorkScope {
                parent: leaf_parent,
                item_id: leaf.id(),
            },
        ))
    }

    async fn isolated(&self, scope: WorkScope) -> DomainResult<()> {
        let cursor = self.changes.cursor(self.owner).await?;
        for (owner, parent) in [
            (self.other, scope.parent),
            (self.owner, WorkParent::Project(scope.parent.project_id())),
            (
                self.owner,
                WorkParent::Task {
                    project_id: scope.parent.project_id(),
                    task_id: Uuid::now_v7(),
                },
            ),
        ] {
            assert_eq!(
                self.work
                    .links(owner, WorkScope { parent, ..scope })
                    .await
                    .unwrap_err()
                    .code(),
                "ENTITY_NOT_FOUND"
            );
            let change = LinkChange::Add(reference(LinkApp::Taskies));
            assert_eq!(
                self.work
                    .change_link(parent, edit(owner, scope.item_id, 1), change)
                    .await
                    .unwrap_err()
                    .code(),
                "ENTITY_NOT_FOUND"
            );
        }
        assert_eq!(self.changes.cursor(self.owner).await?, cursor);
        assert_eq!(self.changes.cursor(self.other).await?, 0);
        Ok(())
    }

    async fn check_rollback(&self, scope: WorkScope, current: Edit) -> DomainResult<()> {
        let before = self.work.links(self.owner, scope).await?;
        let cursor = self.changes.cursor(self.owner).await?;
        let change = || LinkChange::Remove(reference(LinkApp::Taskies));
        let stale = Edit {
            expected_revision: current.expected_revision - 1,
            ..current
        };
        assert_eq!(
            self.work
                .change_link(scope.parent, stale, change())
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        // Both engines are configured to reject the final activity insert at this instant.
        let failure = Edit {
            at: Timestamp::from_microsecond(99).unwrap(),
            ..current
        };
        assert_eq!(
            self.work
                .change_link(scope.parent, failure, change())
                .await
                .unwrap_err()
                .code(),
            "INTERNAL_ERROR"
        );
        assert_eq!(self.work.links(self.owner, scope).await?, before);
        assert_eq!(self.changes.cursor(self.owner).await?, cursor);
        Ok(())
    }

    async fn check_unlink(&self, scope: WorkScope) -> DomainResult<()> {
        let change = || LinkChange::Remove(reference(LinkApp::Taskies));
        let current = edit(self.owner, scope.item_id, 3);
        self.check_rollback(scope, current).await?;
        let cursor = self.changes.cursor(self.owner).await?;
        assert_eq!(
            self.work
                .change_link(scope.parent, current, change())
                .await?,
            4
        );
        let replay = Edit {
            expected_revision: 4,
            ..current
        };
        assert_eq!(
            self.work
                .change_link(scope.parent, replay, change())
                .await?,
            4
        );
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 1);
        let (revision, remaining) = self.work.links(self.owner, scope).await?;
        assert_eq!(revision, 4);
        assert_eq!(remaining.as_slice(), &[reference(LinkApp::Habits)]);
        let history = self
            .work
            .activity(self.owner, scope, PaginationOptions::default())
            .await?;
        assert_eq!(history.total, 4);
        for entry in history.items.iter().skip(1) {
            assert_eq!(entry.changed_fields, ["links"]);
        }
        self.work
            .update(
                scope.parent,
                replay,
                WorkPatch {
                    title: Some("Updated".into()),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(self.work.links(self.owner, scope).await?, (5, remaining));
        Ok(())
    }

    async fn add_links(&self, task: WorkScope, leaf: WorkScope) -> DomainResult<()> {
        let cursor = self.changes.cursor(self.owner).await?;
        for (scope, revision, app) in [
            (task, 2, LinkApp::Taskies),
            (leaf, 1, LinkApp::Taskies),
            (leaf, 2, LinkApp::Habits),
        ] {
            let change = LinkChange::Add(reference(app));
            let target = edit(self.owner, scope.item_id, revision);
            assert_eq!(
                self.work.change_link(scope.parent, target, change).await?,
                revision + 1
            );
        }
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 3);
        let (_, list) = self.work.links(self.owner, leaf).await?;
        assert_eq!(
            list.as_slice(),
            &[reference(LinkApp::Taskies), reference(LinkApp::Habits)]
        );
        let duplicate = LinkChange::Add(reference(LinkApp::Taskies));
        assert_eq!(
            self.work
                .change_link(leaf.parent, edit(self.owner, leaf.item_id, 3), duplicate)
                .await
                .unwrap_err()
                .code(),
            "VALIDATION_ERROR"
        );
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 3);
        Ok(())
    }

    async fn race(&self, task: WorkScope) -> DomainResult<()> {
        let target = edit(self.owner, task.item_id, 3);
        let add = LinkChange::Add(reference(LinkApp::Habits));
        let remove = LinkChange::Remove(reference(LinkApp::Taskies));
        let cursor = self.changes.cursor(self.owner).await?;
        let pair = tokio::join!(
            self.work.change_link(task.parent, target, add),
            self.work.change_link(task.parent, target, remove)
        );
        match pair {
            (Ok(4), Err(error)) | (Err(error), Ok(4)) => assert_eq!(error.code(), "STALE_REVISION"),
            other => panic!("Expected one committed edit and one stale revision, got {other:?}"),
        }
        assert_eq!(self.changes.cursor(self.owner).await?, cursor + 1);
        Ok(())
    }

    async fn exercise(&self) -> DomainResult<()> {
        let (task, leaf) = self.setup().await?;
        self.isolated(leaf).await?;
        let project = task.parent.project_id();
        let before = self.projects.get(self.owner, project).await?;
        assert_eq!(
            self.work.links(self.owner, leaf).await?,
            (1, AppLinks::default())
        );
        self.add_links(task, leaf).await?;
        self.check_unlink(leaf).await?;
        let (revision, list) = self.work.links(self.owner, task).await?;
        assert_eq!(revision, 3);
        assert_eq!(list.as_slice(), &[reference(LinkApp::Taskies)]);
        assert_eq!(self.projects.get(self.owner, project).await?, before);
        self.race(task).await?;
        self.work
            .delete(task.parent, edit(self.owner, task.item_id, 4))
            .await?;
        for scope in [task, leaf] {
            assert_eq!(
                self.work.links(self.owner, scope).await.unwrap_err().code(),
                "ENTITY_NOT_FOUND"
            );
        }
        Ok(())
    }
}

#[tokio::test]
async fn sqlite_work_links() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    sqlx::query(
        "CREATE TRIGGER fail_link BEFORE INSERT ON record_activity
        WHEN NEW.occurred_at=99 BEGIN SELECT RAISE(ABORT, 'test rollback'); END",
    )
    .execute(&pool)
    .await?;
    let store = Store {
        owner: Uuid::from_u128(1),
        other: Uuid::from_u128(2),
        work: WorkService::new(Arc::new(SqliteWorkRepository::new(pool.clone()))),
        projects: ProjectService::new(
            Arc::new(SqliteProjectRepository::new(pool.clone())),
            Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
                pool.clone(),
            )))),
        ),
        changes: Arc::new(SqliteChangeRepository::new(pool)),
    };
    store.exercise().await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_work_links(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    sqlx::query("ALTER TABLE record_activity ADD CONSTRAINT fail_link CHECK (occurred_at <> 99)")
        .execute(&pool)
        .await?;
    let store = Store {
        owner,
        other,
        work: WorkService::new(Arc::new(PgWorkRepository::new(pool.clone()))),
        projects: ProjectService::new(
            Arc::new(PgProjectRepository::new(pool.clone())),
            Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
                pool.clone(),
            )))),
        ),
        changes: Arc::new(PgChangeRepository::new(pool)),
    };
    store.exercise().await?;
    Ok(())
}
