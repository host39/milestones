use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{
    Edit, GoalService, Presentation, ProjectFields, ProjectHeader, ProjectService, Record,
    TaskDetails, WorkFields, WorkHeader, WorkParent, WorkService,
};
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{
    SqliteGoalRepository, SqliteProjectRepository, SqliteWorkRepository,
};
use milestones_tools::{Invocation, ReadError, ReadTool, ReadTools};
use serde_json::{Value, json};
use sqlx::sqlite::SqlitePoolOptions;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const OWNER: Uuid = Uuid::from_u128(1);
const OTHER: Uuid = Uuid::from_u128(2);

fn edit(record: &Record) -> Edit {
    Edit {
        id: record.id(),
        owner: record.owner(),
        expected_revision: record.revision(),
        at: record.updated_at(),
    }
}

struct Fixture {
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
    async fn new() -> TestResult<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        SQLITE_MIGRATOR.run(&pool).await?;
        let goals = Arc::new(GoalService::new(Arc::new(SqliteGoalRepository::new(
            pool.clone(),
        ))));
        let projects =
            ProjectService::new(Arc::new(SqliteProjectRepository::new(pool.clone())), goals);
        let work = WorkService::new(Arc::new(SqliteWorkRepository::new(pool)));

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
            .create(OWNER, None, Timestamp::UNIX_EPOCH, None, fields.clone())
            .await?;
        let second = projects
            .create(OWNER, None, Timestamp::UNIX_EPOCH, None, fields.clone())
            .await?;
        let foreign = projects
            .create(OTHER, None, Timestamp::UNIX_EPOCH, None, fields)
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
        let project = projects.get(OWNER, project.id()).await?;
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

#[tokio::test]
async fn returns_only_planning_summaries_with_bounded_pages() -> TestResult {
    let f = Fixture::new().await?;
    let project = f.project.id();
    let task = f.task.id();
    let subtask = f.subtask.id();
    let invocation = Invocation::ReadOnly {
        owner: OWNER,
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

#[tokio::test]
async fn rejects_disabled_ungranted_and_out_of_scope_reads() -> TestResult {
    let f = Fixture::new().await?;
    let project = f.project.id();
    let task = f.task.id();
    let subtask = f.subtask.id();
    let invocation = Invocation::ReadOnly {
        owner: OWNER,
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
            owner: OWNER,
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

#[tokio::test]
async fn rejects_unknown_tools_and_bad_arguments() -> TestResult {
    let f = Fixture::new().await?;
    let project = f.project.id();
    let invocation = Invocation::ReadOnly {
        owner: OWNER,
        projects: &[project],
    };
    let tools = ReadTools::new(&f.projects, &f.work);
    assert_eq!(
        tools.dispatch(invocation, "update_task", "{}").await,
        Err(ReadError::UnknownTool)
    );
    for args in [
        json!({"projectId": project, "owner": OTHER}),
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
