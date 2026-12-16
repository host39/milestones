mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, GoalPatch, GoalService, LabelFields, LabelPatch, LabelScope, LabelService,
    PaginationOptions, Presentation, ProjectFields, ProjectPatch, ProjectService, SearchService,
    SearchTarget, TaskDetails, TaskStatus, WorkFields, WorkParent, WorkPatch, WorkScope,
    WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    PgGoalRepository, PgLabelRepository, PgProjectRepository, PgSearchRepository, PgWorkRepository,
    SqliteGoalRepository, SqliteLabelRepository, SqliteProjectRepository, SqliteSearchRepository,
    SqliteWorkRepository,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{PgPool, query_scalar};
use uuid::Uuid;

use crate::common::{TestResult, owners};

const NOW: Timestamp = Timestamp::UNIX_EPOCH;

struct Store {
    owner: Uuid,
    goals: Arc<GoalService>,
    projects: ProjectService,
    work: WorkService,
    labels: LabelService,
    search: SearchService,
}

impl Store {
    fn edit(&self, id: Uuid, expected_revision: i64) -> Edit {
        Edit {
            owner: self.owner,
            id,
            expected_revision,
            at: NOW,
        }
    }

    async fn ids(&self, text: &str) -> DomainResult<Vec<Uuid>> {
        let page = self
            .search
            .search(self.owner, text, PaginationOptions::default())
            .await?;
        assert_eq!(page.total, page.items.len() as u64);
        Ok(page.items.into_iter().map(|hit| hit.id).collect())
    }

    async fn task(&self, parent: WorkParent, revision: i64, title: &str) -> DomainResult<Uuid> {
        let fields = WorkFields {
            title: title.to_owned(),
            details: TaskDetails {
                description: "Lancement café".into(),
                ..TaskDetails::default()
            },
            ..WorkFields::default()
        };
        Ok(self
            .work
            .create(parent, self.edit(parent.id(), revision), None, fields)
            .await?
            .id())
    }

    async fn verify(&self, other: Uuid) -> DomainResult<()> {
        let goal = self
            .goals
            .create(
                self.owner,
                None,
                NOW,
                "Café",
                Presentation {
                    description: "Lancement".into(),
                    ..Presentation::default()
                },
                0,
            )
            .await?
            .id();
        let project = self
            .projects
            .create(
                self.owner,
                None,
                NOW,
                None,
                ProjectFields {
                    title: "Cafeteria".into(),
                    presentation: Presentation {
                        description: "Lancement".into(),
                        ..Presentation::default()
                    },
                    readme: "Straße".into(),
                    ..ProjectFields::default()
                },
            )
            .await?
            .id();
        let parent = WorkParent::Project(project);
        let first = self.task(parent, 1, "Cafe\u{301}").await?;
        let second = self.task(parent, 2, "Cafeteria").await?;
        let third = self.task(parent, 3, "Plan").await?;
        self.task(
            WorkParent::Task {
                project_id: project,
                task_id: first,
            },
            1,
            "Hidden",
        )
        .await?;
        let mut tasks = [first, second];
        tasks.sort_unstable();
        let expected = [goal, project, tasks[0], tasks[1], third];
        assert_eq!(self.ids("CAFÉ lanc cafe").await?, expected);
        assert!(self.ids("afeteria").await?.is_empty());
        assert!(self.ids("hidden").await?.is_empty());
        assert_eq!(self.ids("strass:caf").await?, [project]);
        assert!(self.ids("caf* OR 'plan'").await?.is_empty());
        let stranger = self
            .search
            .search(other, "caf", PaginationOptions::default())
            .await?;
        assert_eq!(stranger.total, 0);
        assert!(stranger.items.is_empty());
        self.pagination(project, &expected).await?;
        self.assignments(project, third, &expected).await?;
        self.change_task(project, third).await?;
        self.lifecycle(goal, project).await
    }

    async fn pagination(&self, project: Uuid, expected: &[Uuid]) -> DomainResult<()> {
        for offset in 0..=expected.len() {
            let page = self
                .search
                .search(
                    self.owner,
                    "caf",
                    PaginationOptions {
                        limit: 1,
                        offset: offset as u32,
                    },
                )
                .await?;
            assert_eq!(page.total, expected.len() as u64);
            assert_eq!(
                page.items.first().map(|hit| hit.id),
                expected.get(offset).copied()
            );
            if let Some(hit) = page.items.first() {
                let target = match offset {
                    0 => SearchTarget::Goal,
                    1 => SearchTarget::Project,
                    _ => SearchTarget::Task {
                        project_id: project,
                    },
                };
                assert_eq!(hit.target, target);
            }
        }
        Ok(())
    }

    async fn assignments(&self, project: Uuid, task: Uuid, expected: &[Uuid]) -> DomainResult<()> {
        let work = WorkScope {
            parent: WorkParent::Project(project),
            item_id: task,
        };
        for scope in [LabelScope::Shared, LabelScope::Project(project)] {
            let fields = LabelFields {
                name: "Café, Résumé".into(),
                ..LabelFields::default()
            };
            let label = self
                .labels
                .create(self.owner, scope, None, NOW, fields)
                .await?;
            let link = self
                .labels
                .assign(self.owner, work, label.id(), None, NOW)
                .await?;
            if scope == LabelScope::Shared {
                continue;
            }
            // Repeated labels and the description together still score below one title.
            assert_eq!(self.ids("caf").await?, expected);
            assert_eq!(self.ids("Plan resu lanc").await?, [task]);
            self.labels
                .update(
                    self.edit(label.id(), 1),
                    LabelPatch {
                        name: Some("Operations".into()),
                        ..LabelPatch::default()
                    },
                )
                .await?;
            assert_eq!(self.ids("oper").await?, [task]);
            self.labels.unassign(work, self.edit(link.id(), 1)).await?;
            assert!(self.ids("oper").await?.is_empty());
            assert_eq!(self.ids("resume").await?, [task]);
        }
        Ok(())
    }

    async fn change_task(&self, project: Uuid, task: Uuid) -> DomainResult<()> {
        let parent = WorkParent::Project(project);
        self.work
            .update(
                parent,
                self.edit(task, 1),
                WorkPatch {
                    title: Some("Revised".into()),
                    description: Some("".into()),
                    status: Some(TaskStatus::Done),
                    ..WorkPatch::default()
                },
            )
            .await?;
        assert!(self.ids("plan").await?.is_empty());
        assert_eq!(self.ids("revi caf").await?, [task]);
        assert!(self.ids("revi lanc").await?.is_empty());
        let page = self
            .search
            .search(self.owner, "revi", PaginationOptions::default())
            .await?;
        assert_eq!(page.items[0].title, "Revised");
        assert_eq!(page.items[0].revision, 2);
        self.work.delete(parent, self.edit(task, 2)).await?;
        assert!(self.ids("revi").await?.is_empty());
        assert!(self.ids("resume").await?.is_empty());
        Ok(())
    }

    async fn rollback(&self) -> DomainResult<()> {
        let title = "界".repeat(80);
        let goal = self
            .goals
            .create(self.owner, None, NOW, &title, Presentation::default(), 0)
            .await?;
        let id = goal.id();
        let prefix = "界".repeat(64);
        assert_eq!(self.ids(&prefix).await?, [id]);
        let conflict = self
            .goals
            .update(
                self.edit(id, 1),
                GoalPatch {
                    title: Some("Replaced".into()),
                    description: Some("Second field".into()),
                    ..GoalPatch::default()
                },
            )
            .await;
        assert!(conflict.is_err());
        assert_eq!(self.goals.get(self.owner, id).await?, goal);
        assert_eq!(self.ids(&prefix).await?, [id]);
        assert!(self.ids("replaced").await?.is_empty());
        Ok(())
    }

    async fn lifecycle(&self, goal: Uuid, project: Uuid) -> DomainResult<()> {
        self.goals
            .update(
                self.edit(goal, 1),
                GoalPatch {
                    title: Some("Archive".into()),
                    ..GoalPatch::default()
                },
            )
            .await?;
        assert_eq!(self.ids("arch").await?, [goal]);
        let current = self.projects.get(self.owner, project).await?;
        let archived = self
            .projects
            .update(
                self.edit(project, current.record().revision()),
                ProjectPatch {
                    archived: Some(true),
                    ..ProjectPatch::default()
                },
            )
            .await?;
        assert!(self.ids("caf").await?.is_empty());
        let active = self
            .projects
            .update(
                self.edit(project, archived.record().revision()),
                ProjectPatch {
                    archived: Some(false),
                    readme: Some("Piano".into()),
                    ..ProjectPatch::default()
                },
            )
            .await?;
        assert_eq!(self.ids("caf").await?.len(), 3);
        assert!(self.ids("strass").await?.is_empty());
        assert_eq!(self.ids("pian").await?, [project]);
        self.projects
            .delete(self.edit(project, active.record().revision()))
            .await?;
        assert!(self.ids("caf").await?.is_empty());
        self.goals.delete(self.edit(goal, 2)).await?;
        assert!(self.ids("arch").await?.is_empty());
        Ok(())
    }
}

macro_rules! verify {
    ($pool:ident, $owner:expr, $other:expr, $goals:ident, $projects:ident, $work:ident, $labels:ident, $search:ident) => {{
        let goals = Arc::new(GoalService::new(Arc::new($goals::new($pool.clone()))));
        let store = Store {
            owner: $owner,
            projects: ProjectService::new(
                Arc::new($projects::new($pool.clone())),
                Arc::clone(&goals),
            ),
            goals,
            work: WorkService::new(Arc::new($work::new($pool.clone()))),
            labels: LabelService::new(Arc::new($labels::new($pool.clone()))),
            search: SearchService::new(Arc::new($search::new($pool.clone()))),
        };
        store.verify($other).await?;
        let retired = query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM search_documents JOIN records USING (owner_id, id, kind)
             WHERE deleted_at IS NOT NULL",
        )
        .fetch_one(&$pool)
        .await?;
        assert_eq!(retired, 0);
        // A second nonempty field fails after the source row and revision have changed.
        sqlx::query(
            "CREATE UNIQUE INDEX fail_second_field ON search_documents (owner_id, id)
                     WHERE kind = 'goal' AND terms <> ''",
        )
        .execute(&$pool)
        .await?;
        store.rollback().await?;
    }};
}

#[tokio::test]
async fn sqlite_planning_search() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    verify!(
        pool,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
        SqliteGoalRepository,
        SqliteProjectRepository,
        SqliteWorkRepository,
        SqliteLabelRepository,
        SqliteSearchRepository
    );
    sqlx::query("INSERT INTO search_index(search_index, rank) VALUES ('integrity-check', 1)")
        .execute(&pool)
        .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_planning_search(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    verify!(
        pool,
        owner,
        other,
        PgGoalRepository,
        PgProjectRepository,
        PgWorkRepository,
        PgLabelRepository,
        PgSearchRepository
    );
    Ok(())
}
