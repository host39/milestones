#[path = "../../database/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use jiff::{Timestamp, civil::date};
use milestones_core::{
    Edit, Goal, GoalService, NewView, Presentation, ProjectFields, ProjectHeader, ProjectPatch,
    ProjectService, ProjectView, Record, Schedule, TaskDetails, TaskStatus, ViewLayout,
    ViewService, WorkFields, WorkHeader, WorkParent, WorkPatch, WorkService,
};
use milestones_database::repositories::{
    PgGoalRepository, PgProjectRepository, PgViewRepository, PgWorkRepository,
};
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
    goals: Arc<GoalService>,
    views: ViewService,
    goal: Goal,
    foreign_goal: Goal,
    view: ProjectView,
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
        let projects = ProjectService::new(
            Arc::new(PgProjectRepository::new(pool.clone())),
            Arc::clone(&goals),
        );
        let views = ViewService::new(Arc::new(PgViewRepository::new(pool.clone())));
        let work = WorkService::new(Arc::new(PgWorkRepository::new(pool)));
        let goal = goals
            .create(
                owner,
                None,
                Timestamp::UNIX_EPOCH,
                "Release",
                Presentation {
                    description: "private goal notes".into(),
                    ..Default::default()
                },
                0,
            )
            .await?;
        let foreign_goal = goals
            .create(
                other,
                None,
                Timestamp::UNIX_EPOCH,
                "Foreign",
                Presentation::default(),
                0,
            )
            .await?;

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
            .create(
                owner,
                None,
                Timestamp::UNIX_EPOCH,
                Some(goal.id()),
                fields.clone(),
            )
            .await?;
        let second = projects
            .create(
                owner,
                None,
                Timestamp::UNIX_EPOCH,
                Some(goal.id()),
                fields.clone(),
            )
            .await?;
        let foreign = projects
            .create(
                other,
                None,
                Timestamp::UNIX_EPOCH,
                Some(foreign_goal.id()),
                fields,
            )
            .await?;

        let fields = WorkFields {
            title: "Review".into(),
            details: TaskDetails {
                description: "private task notes".into(),
                schedule: Schedule::new(Some(date(2027, 1, 2)), Some(date(2027, 1, 5)))?,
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
        let project = projects.get(owner, project.id()).await?;
        let view = views
            .create(
                edit(project.record()),
                None,
                NewView {
                    title: "Ready".into(),
                    layout: ViewLayout::Board,
                    filter: "status:todo".into(),
                    sort: Default::default(),
                    order: None,
                },
            )
            .await?;
        Ok(Self {
            owner,
            other,
            projects,
            work,
            goals,
            views,
            goal,
            foreign_goal,
            view,
            project,
            second,
            foreign,
            task,
            sibling,
            subtask,
            other_task,
        })
    }

    fn tools(&self) -> ReadTools<'_> {
        ReadTools::new(&self.projects, &self.work, &self.goals, &self.views)
    }

    async fn read(
        &self,
        invocation: Invocation<'_>,
        name: &str,
        args: Value,
    ) -> Result<Value, ReadError> {
        let result = self
            .tools()
            .dispatch(invocation, name, &args.to_string())
            .await?;
        Ok(serde_json::to_value(result).expect("read result serializes"))
    }
}

fn scheduled(mut task: Value) -> Value {
    task["start"] = json!("2027-01-02");
    task["end"] = json!("2027-01-05");
    task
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
        [
            "get_project",
            "get_task",
            "list_tasks",
            "get_progress",
            "get_goal",
            "get_view",
            "get_project_risk"
        ]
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
        scheduled(task_summary.clone())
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
        scheduled(subtask_summary.clone())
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
    let tools = f.tools();
    assert_eq!(
        tools
            .dispatch(Invocation::Disabled, "get_project", "{")
            .await,
        Err(ReadError::Disabled)
    );
    for tool in ReadTool::ALL
        .into_iter()
        .filter(|tool| *tool != ReadTool::GetGoal)
    {
        let mut args = json!({"projectId": f.second.id()});
        if tool == ReadTool::GetTask {
            args["taskId"] = json!(f.other_task.id());
        } else if tool == ReadTool::GetView {
            args["viewId"] = json!(f.view.id());
        }
        assert_eq!(
            f.read(invocation, tool.name(), args).await,
            Err(ReadError::Forbidden)
        );

        let mut args = json!({"projectId": f.foreign.id()});
        if tool == ReadTool::GetTask {
            args["taskId"] = json!(task);
        } else if tool == ReadTool::GetView {
            args["viewId"] = json!(f.view.id());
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
    let tools = f.tools();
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn goal_and_view_tools_preserve_grants_and_assistant_privacy(pool: PgPool) -> TestResult {
    let f = Fixture::new(pool).await?;
    let project = f.project.id();
    let goal = f.goal.id();
    let view = f.view.id();
    let foreign_goal = f.foreign_goal.id();
    let grant = Invocation::ReadOnly {
        owner: f.owner,
        projects: &[project, f.second.id()],
    };
    let goal_grant = Invocation::ReadGoal {
        owner: f.owner,
        goal,
    };
    let goal_args = json!({"goalId":goal});
    let view_args = json!({"projectId":project,"viewId":view});
    assert_eq!(
        f.read(grant, "get_goal", goal_args.clone()).await,
        Err(ReadError::Forbidden)
    );
    assert_eq!(
        f.read(goal_grant, "get_view", view_args.clone()).await,
        Err(ReadError::Forbidden)
    );
    assert_eq!(
        f.read(goal_grant, "get_goal", json!({"goalId":foreign_goal}))
            .await,
        Err(ReadError::Forbidden)
    );
    assert_eq!(
        f.read(
            Invocation::ReadGoal {
                owner: f.owner,
                goal: foreign_goal
            },
            "get_goal",
            json!({"goalId":foreign_goal})
        )
        .await,
        Err(ReadError::NotFound)
    );
    assert_eq!(
        f.read(
            grant,
            "get_view",
            json!({"projectId":f.second.id(),"viewId":view})
        )
        .await,
        Err(ReadError::NotFound)
    );
    assert_eq!(
        f.read(
            grant,
            "get_view",
            json!({"projectId":project,"viewId":view,"filter":"status:done"})
        )
        .await,
        Err(ReadError::InvalidArguments)
    );
    assert_eq!(
        f.read(grant, "get_view", view_args).await?,
        json!({
            "id":view,"projectId":project,"title":"Ready","layout":"board","filter":"status:todo"
        })
    );

    assert_eq!(f.projects.counts(f.owner, goal).await?.open, 2);
    f.projects
        .set_assistant_excluded(f.owner, f.second.id(), true)
        .await?;
    assert_eq!(
        f.read(goal_grant, "get_goal", goal_args).await?,
        json!({
            "id":goal,"title":"Release","projectCounts":{"open":1,"inProgress":0,"completed":0}
        })
    );
    assert_eq!(f.projects.counts(f.owner, goal).await?.open, 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn project_risk_counts_only_overdue_open_top_level_tasks(pool: PgPool) -> TestResult {
    let f = Fixture::new(pool).await?;
    let project = f.project.id();
    let grant = Invocation::ReadOnly {
        owner: f.owner,
        projects: &[project],
    };
    let parent = WorkParent::Project(project);
    let due = date(2027, 1, 5);
    f.work
        .update(
            parent,
            edit(f.sibling.record()),
            WorkPatch {
                end: Some(Some(due)),
                status: Some(TaskStatus::Done),
                ..Default::default()
            },
        )
        .await?;
    let details = TaskDetails {
        schedule: Schedule::new(None, Some(due))?,
        ..Default::default()
    };
    for (title, removed) in [
        ("Another overdue task", false),
        ("Deleted overdue task", true),
    ] {
        let current = f.projects.get(f.owner, project).await?;
        let task = f
            .work
            .create(
                parent,
                edit(current.record()),
                None,
                WorkFields {
                    title: title.into(),
                    details: details.clone(),
                    ..Default::default()
                },
            )
            .await?;
        if removed {
            f.work.delete(parent, edit(task.record())).await?;
        } else {
            f.work
                .update(
                    parent,
                    edit(task.record()),
                    WorkPatch {
                        status: Some(TaskStatus::InProgress),
                        ..Default::default()
                    },
                )
                .await?;
        }
    }

    let tools = f.tools();
    let today = "2027-01-05T23:59:59Z".parse()?;
    let tomorrow = "2027-01-06T00:00:00Z".parse()?;
    assert_eq!(
        tools
            .project_risk(grant, project, today)
            .await?
            .overdue_open_top_level_tasks,
        Some(0)
    );
    assert_eq!(
        tools
            .project_risk(grant, project, tomorrow)
            .await?
            .overdue_open_top_level_tasks,
        Some(2)
    );

    let current = f.projects.get(f.owner, project).await?;
    f.projects
        .update(
            edit(current.record()),
            ProjectPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        f.read(grant, "get_project_risk", json!({"projectId":project}))
            .await?,
        json!({
            "projectId":project,"overdueOpenTopLevelTasks":null
        })
    );
    Ok(())
}
