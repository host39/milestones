#[path = "../../database/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    Edit, GoalService, Presentation, ProjectFields, ProjectHeader, ProjectService, Record,
    TaskDetails, WorkFields, WorkHeader, WorkParent, WorkService,
};
use milestones_database::repositories::{PgGoalRepository, PgProjectRepository, PgWorkRepository};
use milestones_tools::{Invocation, ReadError, ReadTool, ReadTools};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, owners};

fn edit(record: &Record) -> Edit {
    Edit {
        id: record.id(),
        owner: record.owner(),
        expected_revision: record.revision(),
        at: record.updated_at(),
    }
}

struct Fixture {
    owner: Uuid,
    other: Uuid,
    projects: ProjectService,
    work: WorkService,
    project: ProjectHeader,
    second: ProjectHeader,
    foreign: ProjectHeader,
    task: WorkHeader,
    sibling: WorkHeader,
    subtask: WorkHeader,
    other_task: WorkHeader,
}

impl Fixture {
    async fn new(pool: PgPool) -> Result<Self, milestones_core::BoxError> {
        let (owner, other) = owners(&pool).await?;
        let goals = Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        ))));
        let projects = ProjectService::new(Arc::new(PgProjectRepository::new(pool.clone())), goals);
        let work = WorkService::new(Arc::new(PgWorkRepository::new(pool)));

        let fields = ProjectFields {
            title: "Launch".into(),
            presentation: Presentation {
                description: "private project notes".into(),
                icon: "https://example.test/private".into(),
                ..Default::default()
            },
            readme: "private readme".into(),
            ..Default::default()
        };
        let project = projects
            .create(owner, None, Timestamp::UNIX_EPOCH, None, fields.clone())
            .await?;
        let second = projects
            .create(owner, None, Timestamp::UNIX_EPOCH, None, fields.clone())
            .await?;
        let foreign = projects
            .create(other, None, Timestamp::UNIX_EPOCH, None, fields)
            .await?;

        let fields = WorkFields {
            title: "Review".into(),
            details: TaskDetails {
                description: "private task notes".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let parent = WorkParent::Project(project.id());
        let task = work
            .create(parent, edit(project.record()), None, fields.clone())
            .await?;
        let project = projects.get(owner, project.id()).await?;
        let sibling = work
            .create(
                parent,
                edit(project.record()),
                None,
                WorkFields {
                    title: "Ship".into(),
                    order: 1,
                    ..Default::default()
                },
            )
            .await?;
        let subtask = work
            .create(
                WorkParent::Task {
                    project_id: project.id(),
                    task_id: task.id(),
                },
                edit(task.record()),
                None,
                fields.clone(),
            )
            .await?;
        let other_task = work
            .create(
                WorkParent::Project(second.id()),
                edit(second.record()),
                None,
                fields,
            )
            .await?;
        Ok(Self {
            owner,
            other,
            projects,
            work,
            project,
            second,
            foreign,
            task,
            sibling,
            subtask,
            other_task,
        })
    }

    async fn read(
        &self,
        invocation: Invocation<'_>,
        name: &str,
        args: Value,
    ) -> Result<Value, ReadError> {
        let result = ReadTools::new(&self.projects, &self.work)
            .dispatch(invocation, name, &args.to_string())
            .await?;
        Ok(serde_json::to_value(result).expect("read result serializes"))
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn returns_only_planning_summaries_with_bounded_pages(pool: PgPool) -> TestResult {
    let f = Fixture::new(pool).await?;
    let project = f.project.id();
    let task = f.task.id();
    let subtask = f.subtask.id();
    let invocation = Invocation::ReadOnly {
        owner: f.owner,
        projects: &[project],
    };

    assert_eq!(
        ReadTool::ALL.map(ReadTool::name),
        ["get_project", "get_task", "list_tasks", "get_progress"]
    );
    assert_eq!(
        f.read(invocation, "get_project", json!({"projectId": project}))
            .await?,
        json!({"id": project, "title": "Launch", "status": "open", "archived": false})
    );
    let task_summary = json!({
        "id": task, "projectId": project, "parentTaskId": null, "title": "Review", "status": "todo"
    });
    assert_eq!(
        f.read(
            invocation,
            "get_task",
            json!({"projectId": project, "taskId": task})
        )
        .await?,
        task_summary
    );
    let subtask_summary = json!({
        "id": subtask, "projectId": project, "parentTaskId": task, "title": "Review", "status": "todo"
    });
    assert_eq!(
        f.read(
            invocation,
            "get_task",
            json!({"projectId": project, "parentTaskId": task, "taskId": subtask})
        )
        .await?,
        subtask_summary
    );
    assert_eq!(
        f.read(
            invocation,
            "list_tasks",
            json!({"projectId": project, "limit": 1})
        )
        .await?,
        json!({"items": [task_summary], "total": 2, "offset": 0})
    );
    let page = f
        .read(
            invocation,
            "list_tasks",
            json!({"projectId": project, "limit": 1, "offset": 1}),
        )
        .await?;
    assert_eq!(page["items"][0]["id"], json!(f.sibling.id()));
    assert_eq!(page["offset"], json!(1));
    assert_eq!(
        f.read(
            invocation,
            "list_tasks",
            json!({"projectId": project, "parentTaskId": task})
        )
        .await?,
        json!({"items": [subtask_summary], "total": 1, "offset": 0})
    );
    assert_eq!(
        f.read(invocation, "get_progress", json!({"projectId": project}))
            .await?,
        json!({"projectId": project, "done": 0, "total": 2})
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn rejects_disabled_ungranted_and_out_of_scope_reads(pool: PgPool) -> TestResult {
    let f = Fixture::new(pool).await?;
    let project = f.project.id();
    let task = f.task.id();
    let subtask = f.subtask.id();
    let invocation = Invocation::ReadOnly {
        owner: f.owner,
        projects: &[project],
    };
    let tools = ReadTools::new(&f.projects, &f.work);
    assert_eq!(
        tools
            .dispatch(Invocation::Disabled, "get_project", "{")
            .await,
        Err(ReadError::Disabled)
    );
    for tool in ReadTool::ALL {
        let mut args = json!({"projectId": f.second.id()});
        if tool == ReadTool::GetTask {
            args["taskId"] = json!(f.other_task.id());
        }
        assert_eq!(
            f.read(invocation, tool.name(), args).await,
            Err(ReadError::Forbidden)
        );

        let mut args = json!({"projectId": f.foreign.id()});
        if tool == ReadTool::GetTask {
            args["taskId"] = json!(task);
        }
        let foreign_grant = Invocation::ReadOnly {
            owner: f.owner,
            projects: &[f.foreign.id()],
        };
        assert_eq!(
            f.read(foreign_grant, tool.name(), args).await,
            Err(ReadError::NotFound)
        );
    }
    for parent in [f.other_task.id(), subtask] {
        assert_eq!(
            f.read(
                invocation,
                "list_tasks",
                json!({"projectId": project, "parentTaskId": parent})
            )
            .await,
            Err(ReadError::NotFound)
        );
    }
    for args in [
        json!({"projectId": project, "taskId": subtask}),
        json!({"projectId": project, "taskId": f.other_task.id()}),
        json!({"projectId": project, "parentTaskId": f.sibling.id(), "taskId": subtask}),
    ] {
        assert_eq!(
            f.read(invocation, "get_task", args).await,
            Err(ReadError::NotFound)
        );
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn rejects_unknown_tools_and_bad_arguments(pool: PgPool) -> TestResult {
    let f = Fixture::new(pool).await?;
    let project = f.project.id();
    let invocation = Invocation::ReadOnly {
        owner: f.owner,
        projects: &[project],
    };
    let tools = ReadTools::new(&f.projects, &f.work);
    assert_eq!(
        tools.dispatch(invocation, "update_task", "{}").await,
        Err(ReadError::UnknownTool)
    );
    for args in [
        json!({"projectId": project, "owner": f.other}),
        json!({"projectId": project, "allowedProjectIds": [project]}),
        json!({"projectId": project, "enabled": true}),
        json!({"projectId": "invalid"}),
        json!({"projectId": project, "parentTaskId": 1}),
        json!({"projectId": project, "limit": 0}),
        json!({"projectId": project, "limit": 51}),
        json!({"projectId": project, "limit": 1.5}),
        json!({"projectId": project, "offset": -1}),
        json!({"projectId": project, "offset": 10_001}),
        json!({}),
        json!([project]),
    ] {
        assert_eq!(
            f.read(invocation, "list_tasks", args).await,
            Err(ReadError::InvalidArguments)
        );
    }
    for bad in [
        format!(r#"{{"projectId":"{project}","projectId":"{project}"}}"#),
        format!(r#"{{"projectId":"{project}"}} trailing"#),
        format!(r#"{{"projectId":"{project}"}}{}"#, " ".repeat(1024)),
    ] {
        assert_eq!(
            tools.dispatch(invocation, "get_project", &bad).await,
            Err(ReadError::InvalidArguments)
        );
    }
    Ok(())
}
