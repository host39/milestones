//! SQLx creates a disposable database per test on the local PostgreSQL test service.

mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    DomainResult, Edit, GoalService, LabelFields, LabelPatch, LabelScope, LabelService,
    PaginationOptions, ProjectFields, ProjectService, Record, Role, WorkFields, WorkParent,
    WorkScope, WorkService,
};
use milestones_database::repositories::{
    PgGoalRepository, PgLabelRepository, PgProjectRepository, PgWorkRepository,
};
use sqlx::{PgPool, query_as, query_scalar};
use uuid::Uuid;

use crate::common::{TestResult, owners};

fn at(micros: i64) -> Timestamp {
    Timestamp::from_microsecond(micros).expect("valid fixture clock")
}

fn edit(record: &Record, micros: i64) -> Edit {
    Edit {
        owner: record.owner(),
        actor: record.owner(),
        id: record.id(),
        expected_revision: record.revision(),
        at: at(micros),
    }
}

fn rename(name: &str) -> LabelPatch {
    LabelPatch {
        name: Some(name.into()),
        ..LabelPatch::default()
    }
}

fn fields(name: &str) -> LabelFields {
    LabelFields {
        name: name.into(),
        color: [255, 0, 92],
        description: "Training\nplan".into(),
    }
}

struct Fixture {
    labels: LabelService,
    projects: ProjectService,
    work: WorkService,
    project_id: Uuid,
    task: WorkScope,
    leaf: WorkScope,
}

async fn fixture(pool: &PgPool, owner: Uuid) -> DomainResult<Fixture> {
    let projects = ProjectService::new(
        Arc::new(PgProjectRepository::new(pool.clone())),
        Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        )))),
    );
    let work = WorkService::new(Arc::new(PgWorkRepository::new(pool.clone())));
    let labels = LabelService::new(Arc::new(PgLabelRepository::new(pool.clone())));
    let project = projects
        .create(
            owner,
            None,
            at(0),
            None,
            ProjectFields {
                title: "Race".into(),
                ..Default::default()
            },
        )
        .await?;
    let project_id = project.id();
    let parent = WorkParent::Project(project_id);
    let task = work
        .create(
            parent,
            edit(project.record(), 1),
            None,
            WorkFields {
                title: "Run".into(),
                ..Default::default()
            },
        )
        .await?;
    let steps = WorkParent::Task {
        project_id,
        task_id: task.id(),
    };
    let leaf = work
        .create(
            steps,
            edit(task.record(), 2),
            None,
            WorkFields {
                title: "Stretch".into(),
                ..Default::default()
            },
        )
        .await?;
    Ok(Fixture {
        labels,
        projects,
        work,
        project_id,
        task: WorkScope {
            parent,
            item_id: task.id(),
        },
        leaf: WorkScope {
            parent: steps,
            item_id: leaf.id(),
        },
    })
}

async fn link(pool: &PgPool, id: Uuid) -> sqlx::Result<(i64, Option<i64>, bool)> {
    query_as("SELECT r.revision,r.deleted_at,a.active FROM label_assignments a JOIN records r USING(owner_id,id,kind) WHERE r.id=$1")
        .bind(id).fetch_one(pool).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn visibility_and_assignment_follow_owner_and_project_scope(pool: PgPool) -> TestResult {
    let (owner, other_owner) = owners(&pool).await?;
    let f = fixture(&pool, owner).await?;
    let other = fixture(&pool, owner).await?;
    let labels = &f.labels;
    let page = PaginationOptions::default();
    let local = LabelScope::Project(f.project_id);
    let shared = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
        .await?;
    let id = Uuid::now_v7();
    let label = labels
        .create(owner, local, Some(id), at(3), fields(" Local "))
        .await?;
    assert_eq!(label.id(), id);
    assert_eq!(labels.get(owner, id).await?, label);
    assert_eq!(
        labels.get(other_owner, id).await.unwrap_err().code(),
        "ENTITY_NOT_FOUND"
    );
    assert!(
        labels
            .available(other_owner, f.project_id, Role::Owner, page)
            .await
            .is_err()
    );
    assert_eq!(
        labels.list(owner, local, page).await?.items,
        std::slice::from_ref(&label)
    );
    assert_eq!(
        labels
            .available(owner, other.project_id, Role::Owner, page)
            .await?
            .items,
        [shared]
    );
    assert_eq!(
        labels
            .available(owner, f.project_id, Role::Editor, page)
            .await?
            .total,
        2
    );
    let change = edit(label.record(), 4);
    assert_eq!(labels.update(change, rename("Local")).await?, label);
    let renamed = labels.update(change, rename("New")).await?;
    assert_eq!(renamed.scope(), local);
    assert_eq!(labels.get(owner, id).await?, renamed);
    assert_eq!(
        labels.delete(change).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(
        labels
            .assign(owner, other.task, id, None, at(5))
            .await
            .unwrap_err()
            .code(),
        "LABEL_SCOPE"
    );
    assert!(
        labels
            .assign(other_owner, f.task, id, None, at(5))
            .await
            .is_err()
    );
    let wrong = WorkScope {
        parent: f.task.parent,
        item_id: f.leaf.item_id,
    };
    assert!(labels.assign(owner, wrong, id, None, at(5)).await.is_err());
    let assigned = labels.assign(owner, f.leaf, id, None, at(5)).await?;
    assert_eq!(
        labels
            .available(owner, f.project_id, Role::Viewer, page)
            .await?
            .items,
        [renamed]
    );
    assert_eq!(
        labels.assignments(owner, f.leaf, page).await?.items,
        [assigned]
    );
    assert_eq!(labels.assignments(owner, f.task, page).await?.total, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn duplicate_links_and_reserved_ids_are_distinct_and_tombstones_release_the_pair(
    pool: PgPool,
) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let Fixture {
        labels, work, task, ..
    } = fixture(&pool, owner).await?;
    let before = work.get(owner, task.parent, task.item_id).await?;
    let label = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
        .await?;
    let left = Uuid::now_v7();
    let right = Uuid::now_v7();
    let results = tokio::join!(
        labels.assign(owner, task, label.id(), Some(left), at(4)),
        labels.assign(owner, task, label.id(), Some(right), at(4))
    );
    let (saved, rejected, unused) = match results {
        (Ok(saved), Err(err)) => (saved, err, right),
        (Err(err), Ok(saved)) => (saved, err, left),
        other => panic!("expected exactly one assignment, got {other:?}"),
    };
    assert_eq!(rejected.code(), "DUPLICATE_ASSIGNMENT");
    let reserved: bool = query_scalar("SELECT EXISTS(SELECT 1 FROM records WHERE id=$1)")
        .bind(unused)
        .fetch_one(&pool)
        .await?;
    assert!(!reserved);
    let remove = edit(saved.record(), 5);
    let stale = Edit {
        expected_revision: 2,
        ..remove
    };
    assert_eq!(
        labels.unassign(task, stale).await.unwrap_err().code(),
        "STALE_REVISION"
    );
    assert_eq!(link(&pool, saved.id()).await?, (1, None, true));
    labels.unassign(task, remove).await?;
    assert_eq!(link(&pool, saved.id()).await?, (2, Some(5), false));
    let duplicate = labels
        .assign(owner, task, label.id(), Some(saved.id()), at(6))
        .await;
    assert_eq!(duplicate.unwrap_err().code(), "DUPLICATE_ID");
    let assigned = labels
        .assign(owner, task, label.id(), Some(unused), at(6))
        .await?;
    assert_eq!(link(&pool, assigned.id()).await?, (1, None, true));
    assert_eq!(work.get(owner, task.parent, task.item_id).await?, before);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn newer_links_force_rollback_of_each_affected_cascade(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let Fixture {
        labels,
        projects,
        work,
        project_id,
        task,
        leaf,
    } = fixture(&pool, owner).await?;
    let label = labels
        .create(
            owner,
            LabelScope::Project(project_id),
            None,
            at(3),
            fields("Local"),
        )
        .await?;
    let a = labels.assign(owner, task, label.id(), None, at(4)).await?;
    let b = labels.assign(owner, leaf, label.id(), None, at(8)).await?;
    let project = projects.get(owner, project_id).await?;
    let parent = work.get(owner, task.parent, task.item_id).await?;
    let step = work.get(owner, leaf.parent, leaf.item_id).await?;
    for failed in [
        labels.delete(edit(label.record(), 5)).await,
        work.delete(leaf.parent, edit(step.record(), 5)).await,
        work.delete(task.parent, edit(parent.record(), 5)).await,
        projects.delete(edit(project.record(), 5)).await,
    ] {
        assert_eq!(failed.unwrap_err().code(), "STALE_REVISION");
        assert_eq!(link(&pool, a.id()).await?, (1, None, true));
        assert_eq!(link(&pool, b.id()).await?, (1, None, true));
    }
    assert_eq!(projects.get(owner, project_id).await?, project);
    assert_eq!(labels.get(owner, label.id()).await?, label);
    work.delete(task.parent, edit(parent.record(), 9)).await?;
    for id in [a.id(), b.id()] {
        assert_eq!(link(&pool, id).await?, (2, Some(9), false));
    }
    assert_eq!(labels.get(owner, label.id()).await?, label);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn overlapping_project_and_shared_label_removals_do_not_double_bump(
    pool: PgPool,
) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let Fixture {
        labels,
        projects,
        project_id,
        task,
        leaf,
        ..
    } = fixture(&pool, owner).await?;
    let other = fixture(&pool, owner).await?;
    let shared = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
        .await?;
    let local = labels
        .create(
            owner,
            LabelScope::Project(project_id),
            None,
            at(3),
            fields("Local"),
        )
        .await?;
    let survivor = labels
        .create(owner, LabelScope::Shared, None, at(3), fields("Other"))
        .await?;
    let mut removed = Vec::new();
    for scope in [task, leaf, other.task] {
        removed.push(
            labels
                .assign(owner, scope, shared.id(), None, at(4))
                .await?,
        );
    }
    removed.push(labels.assign(owner, leaf, local.id(), None, at(4)).await?);
    let kept = labels
        .assign(owner, other.task, survivor.id(), None, at(4))
        .await?;
    let project = projects.get(owner, project_id).await?;
    tokio::try_join!(
        projects.delete(edit(project.record(), 5)),
        labels.delete(edit(shared.record(), 5)),
    )?;
    for assignment in removed {
        assert_eq!(link(&pool, assignment.id()).await?, (2, Some(5), false));
    }
    assert!(labels.get(owner, local.id()).await.is_err());
    assert_eq!(link(&pool, kept.id()).await?, (1, None, true));
    assert_eq!(labels.get(owner, survivor.id()).await?, survivor);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn assignment_cannot_outlive_concurrent_label_or_work_removal(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    for delete_label in [true, false] {
        let Fixture {
            labels, work, leaf, ..
        } = fixture(&pool, owner).await?;
        let label = labels
            .create(owner, LabelScope::Shared, None, at(3), fields("Shared"))
            .await?;
        let item = work.get(owner, leaf.parent, leaf.item_id).await?;
        let remove = async {
            if delete_label {
                labels.delete(edit(label.record(), 5)).await
            } else {
                work.delete(leaf.parent, edit(item.record(), 5)).await
            }
        };
        let (deleted, assigned) =
            tokio::join!(remove, labels.assign(owner, leaf, label.id(), None, at(4)));
        deleted?;
        match assigned {
            Ok(saved) => assert_eq!(link(&pool, saved.id()).await?, (2, Some(5), false)),
            Err(error) => assert_eq!(error.code(), "ENTITY_NOT_FOUND"),
        }
    }
    Ok(())
}
