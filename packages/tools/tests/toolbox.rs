#[path = "../../database/tests/common/mod.rs"]
mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::mcp::McpGrant;
use milestones_core::{
    AttachmentService, BackupProjects, CopyService, DependencyService, DomainResult, Edit,
    FieldService, FieldType, GoalService, LabelService, NewField, ProjectService, SearchService,
    ViewService, WorkService,
};
use milestones_database::repositories::{
    PgAttachmentRepository, PgDependencyRepository, PgFieldRepository, PgGoalRepository,
    PgLabelRepository, PgProjectRepository, PgSearchRepository, PgViewRepository, PgWorkRepository,
};
use milestones_tools::{Access, BackupState, Backups, CallError, Services, Toolbox};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, owners};

/// Records the selection of each requested backup.
#[derive(Default)]
struct RequestedBackups(Mutex<Vec<Option<Vec<Uuid>>>>);

#[async_trait]
impl Backups for RequestedBackups {
    async fn create(
        &self,
        _: Uuid,
        projects: Option<&BackupProjects>,
        include_attachments: bool,
    ) -> DomainResult<BackupState> {
        let ids = projects.map(|projects| projects.ids().to_vec());
        self.0.lock().expect("backups").push(ids);
        Ok(BackupState {
            id: Uuid::now_v7(),
            status: "queued".into(),
            requested_at: "2027-01-01T00:00:00Z".into(),
            size_bytes: None,
            selected_projects: None,
            include_attachments,
        })
    }

    async fn current(&self, _: Uuid) -> DomainResult<Option<BackupState>> {
        Ok(None)
    }
}

struct Fixture {
    owner: Uuid,
    other: Uuid,
    services: Services,
    backups: Arc<RequestedBackups>,
    grant: McpGrant,
}

impl Fixture {
    async fn new(pool: PgPool) -> Result<Self, milestones_core::BoxError> {
        let (owner, other) = owners(&pool).await?;
        let goals = Arc::new(GoalService::new(Arc::new(PgGoalRepository::new(
            pool.clone(),
        ))));
        let backups = Arc::new(RequestedBackups::default());
        let projects = Arc::new(ProjectService::new(
            Arc::new(PgProjectRepository::new(pool.clone())),
            Arc::clone(&goals),
        ));
        let work = Arc::new(WorkService::new(Arc::new(PgWorkRepository::new(
            pool.clone(),
        ))));
        let fields = Arc::new(FieldService::new(Arc::new(PgFieldRepository::new(
            pool.clone(),
        ))));
        let views = Arc::new(ViewService::new(Arc::new(PgViewRepository::new(
            pool.clone(),
        ))));
        let labels = Arc::new(LabelService::new(Arc::new(PgLabelRepository::new(
            pool.clone(),
        ))));
        let services = Services {
            copies: Arc::new(CopyService {
                projects: Arc::clone(&projects),
                fields: Arc::clone(&fields),
                views: Arc::clone(&views),
                labels: Arc::clone(&labels),
                work: Arc::clone(&work),
            }),
            projects,
            goals,
            work,
            dependencies: Arc::new(DependencyService::new(Arc::new(
                PgDependencyRepository::new(pool.clone()),
            ))),
            fields,
            views,
            labels,
            search: Arc::new(SearchService::new(Arc::new(PgSearchRepository::new(
                pool.clone(),
            )))),
            attachments: Some(Arc::new(AttachmentService::new(Arc::new(
                PgAttachmentRepository::new(pool),
            )))),
            backups: Some(Arc::clone(&backups) as Arc<dyn Backups>),
        };
        Ok(Self {
            owner,
            other,
            services,
            backups,
            grant: McpGrant {
                projects: Vec::new(),
                every_project: true,
                allow_destructive: true,
            },
        })
    }

    fn toolbox(&self) -> Toolbox<'_> {
        Toolbox {
            services: &self.services,
            owner: self.owner,
            grant: &self.grant,
            writable: true,
            now: Timestamp::now(),
        }
    }

    async fn call(&self, name: &str, arguments: Value) -> Result<Value, CallError> {
        let toolbox = self.toolbox();
        toolbox.call(toolbox.find(name)?, arguments).await
    }

    /// Create a project and grant it.
    async fn project(&mut self, title: &str) -> Result<Uuid, CallError> {
        let project = self.call("create_project", json!({"title": title})).await?;
        let id = id(&project);
        self.grant.projects.push(id);
        self.grant.projects.sort_unstable();
        Ok(id)
    }
}

fn id(record: &Value) -> Uuid {
    record["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("record ID")
}

fn titles(page: &Value) -> Vec<&str> {
    let items = page["items"].as_array().expect("items");
    items
        .iter()
        .filter_map(|item| item["title"].as_str())
        .collect()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn plans_a_goal_from_project_to_subtask(pool: PgPool) -> TestResult {
    let mut fixture = Fixture::new(pool).await?;
    let goal = fixture
        .call(
            "create_goal",
            json!({"title": "Release", "description": "**Why**"}),
        )
        .await?;
    let project = fixture.project("Launch").await?;
    let current = fixture
        .call("get_project", json!({"projectId": project}))
        .await?;
    assert_eq!(current["progress"], json!({"done": 0, "total": 0}));
    let updated = fixture
        .call(
            "update_project",
            json!({
                "projectId": project, "revision": current["revision"], "goalId": goal["id"],
                "start": "2027-01-01", "end": "2027-02-01", "status": "inProgress",
            }),
        )
        .await?;
    assert_eq!(updated["goalId"], goal["id"]);
    assert_eq!(updated["end"], "2027-02-01");
    let counts = fixture
        .call("get_goal", json!({"goalId": goal["id"]}))
        .await?;
    assert_eq!(
        counts["projectCounts"],
        json!({"open": 0, "inProgress": 1, "completed": 0})
    );
    assert_eq!(counts["description"], "**Why**");

    let task = fixture
        .call(
            "create_task",
            json!({
                "projectId": project, "title": "Write notes", "priority": "high",
                "end": "2027-01-10", "estimate": 3,
            }),
        )
        .await?;
    assert_eq!(task["priority"], "high");
    let subtask = fixture
        .call(
            "create_task",
            json!({"projectId": project, "parentTaskId": task["id"], "title": "Draft"}),
        )
        .await?;
    assert_eq!(subtask["parentTaskId"], task["id"]);
    let nested = fixture
        .call(
            "create_task",
            json!({"projectId": project, "parentTaskId": subtask["id"], "title": "Too deep"}),
        )
        .await;
    assert!(matches!(nested, Err(CallError::Arguments(_))));

    let task = fixture
        .call("get_task", json!({"taskId": task["id"]}))
        .await?;
    let edit = json!({
        "taskId": task["id"], "revision": task["revision"], "status": "done",
        "end": null, "estimate": null, "description": "Done early",
    });
    let done = fixture.call("update_task", edit.clone()).await?;
    assert_eq!(done["status"], "done");
    assert_eq!(
        (&done["end"], &done["estimate"]),
        (&Value::Null, &Value::Null)
    );
    let stale = fixture
        .call("update_task", edit)
        .await
        .expect_err("stale revision");
    assert_eq!(
        stale.to_string(),
        "The record has changed. Reload it before editing."
    );

    let open = fixture
        .call(
            "list_tasks",
            json!({"projectId": project, "filter": "is:open"}),
        )
        .await?;
    assert!(titles(&open).is_empty());
    let subtasks = fixture
        .call(
            "list_tasks",
            json!({"projectId": project, "parentTaskId": task["id"]}),
        )
        .await?;
    assert_eq!(titles(&subtasks), ["Draft"]);
    let found = fixture.call("search", json!({"text": "rel"})).await?;
    assert_eq!(titles(&found), ["Release"]);
    assert_eq!(found["items"][0]["kind"], "goal");

    let listed = fixture
        .toolbox()
        .read_resource("milestones://projects")
        .await?;
    assert_eq!(titles(&listed), ["Launch"]);
    let read = fixture
        .toolbox()
        .read_resource(&format!("milestones://goals/{}", id(&goal)))
        .await?;
    assert_eq!(read["title"], "Release");
    let unknown = fixture.toolbox().read_resource("milestones://tasks").await;
    assert!(matches!(unknown, Err(CallError::UnknownResource)));

    let goal = fixture
        .call("get_goal", json!({"goalId": goal["id"]}))
        .await?;
    fixture
        .call(
            "delete_goal",
            json!({"goalId": goal["id"], "revision": goal["revision"]}),
        )
        .await?;
    let gone = fixture
        .call("get_goal", json!({"goalId": goal["id"]}))
        .await;
    assert!(matches!(gone, Err(CallError::OutOfReach)));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn organizes_tasks_with_labels_fields_views_and_dependencies(pool: PgPool) -> TestResult {
    let mut fixture = Fixture::new(pool).await?;
    let project = fixture.project("Launch").await?;
    let task = |title: &'static str, start: &'static str, end: &'static str| json!({"projectId": project, "title": title, "start": start, "end": end});
    let first = fixture
        .call("create_task", task("First", "2027-01-01", "2027-01-10"))
        .await?;
    let second = fixture
        .call("create_task", task("Second", "2027-01-05", "2027-01-20"))
        .await?;

    let label = fixture
        .call(
            "create_label",
            json!({"projectId": project, "name": "Docs", "color": [1, 2, 3]}),
        )
        .await?;
    let shared = fixture
        .call(
            "create_label",
            json!({"name": "Urgent", "color": [9, 9, 9]}),
        )
        .await?;
    assert_eq!(shared["projectId"], Value::Null);
    let labels = fixture
        .call("list_labels", json!({"projectId": project}))
        .await?;
    assert_eq!(labels["items"].as_array().map(Vec::len), Some(2));
    let assigned = fixture
        .call(
            "assign_label",
            json!({"taskId": first["id"], "labelId": label["id"]}),
        )
        .await?;
    let read = fixture
        .call("get_task", json!({"taskId": first["id"]}))
        .await?;
    assert_eq!(read["labels"], json!([assigned]));
    fixture
        .call(
            "unassign_label",
            json!({"taskId": first["id"], "assignmentId": assigned["id"], "revision": assigned["revision"]}),
        )
        .await?;
    fixture
        .call(
            "delete_label",
            json!({"labelId": label["id"], "revision": label["revision"]}),
        )
        .await?;

    let dependency = fixture
        .call(
            "add_dependency",
            json!({"blocker": {"taskId": first["id"]}, "blocked": {"taskId": second["id"]}}),
        )
        .await?;
    let listed = fixture
        .call("list_dependencies", json!({"projectId": project}))
        .await?;
    assert_eq!(listed["items"], json!([dependency]));
    let warnings = fixture.call("list_schedule_warnings", json!({})).await?;
    assert_eq!(
        warnings["items"],
        json!([{"dependency": dependency, "blockerEnd": "2027-01-10", "blockedStart": "2027-01-05"}])
    );
    fixture
        .call(
            "remove_dependency",
            json!({"dependencyId": dependency["id"], "revision": dependency["revision"]}),
        )
        .await?;

    let current = fixture
        .services
        .projects
        .get(fixture.owner, project)
        .await?;
    let field = fixture
        .services
        .fields
        .create(
            Edit {
                owner: fixture.owner,
                actor: fixture.owner,
                id: project,
                expected_revision: current.record().revision(),
                at: Timestamp::now(),
            },
            NewField {
                title: "Budget".into(),
                field_type: FieldType::Number,
                unit: None,
                order: None,
            },
        )
        .await?;
    let fields = fixture
        .call("list_fields", json!({"projectId": project}))
        .await?;
    assert_eq!(fields["items"][0]["type"], "number");
    let reference = json!({"taskId": second["id"], "fieldId": field.id()});
    let before = fixture.call("get_field_value", reference.clone()).await?;
    assert_eq!(before["value"], Value::Null);
    let mut change = reference.clone();
    change["revision"] = before["taskRevision"].clone();
    assert!(
        fixture
            .call("set_field_value", change.clone())
            .await
            .is_err(),
        "an omitted value must not clear the field"
    );
    change["value"] = json!("many");
    assert!(matches!(
        fixture.call("set_field_value", change.clone()).await,
        Err(CallError::Arguments(_))
    ));
    change["value"] = json!(12.5);
    fixture.call("set_field_value", change).await?;
    let after = fixture.call("get_field_value", reference).await?;
    assert_eq!(after["value"], 12.5);

    let view = fixture
        .call(
            "create_view",
            json!({"projectId": project, "title": "Late", "layout": "table", "filter": "due:>2027-01-15"}),
        )
        .await?;
    let shown = fixture
        .call(
            "run_view",
            json!({"projectId": project, "viewId": view["id"]}),
        )
        .await?;
    assert_eq!(titles(&shown), ["Second"]);
    let all = fixture
        .call(
            "run_view",
            json!({"projectId": project, "viewId": view["id"], "filter": ""}),
        )
        .await?;
    assert_eq!(titles(&all).len(), 2);
    fixture
        .call(
            "delete_view",
            json!({"projectId": project, "viewId": view["id"], "revision": view["revision"]}),
        )
        .await?;

    fixture
        .call(
            "add_comment",
            json!({"taskId": first["id"], "body": "Looks good"}),
        )
        .await?;
    let comments = fixture
        .call("list_comments", json!({"taskId": first["id"]}))
        .await?;
    assert_eq!(comments["items"][0]["body"], "Looks good");
    let files = fixture
        .call("list_attachments", json!({"taskId": first["id"]}))
        .await?;
    assert_eq!(files, json!({"items": [], "nextOffset": null}));

    let mut targets = Vec::new();
    for task in [&first, &second] {
        let task = fixture
            .call("get_task", json!({"taskId": task["id"]}))
            .await?;
        targets.push(json!({"taskId": task["id"], "revision": task["revision"]}));
    }
    let bulk = fixture
        .call(
            "update_tasks",
            json!({"projectId": project, "tasks": targets, "status": "done"}),
        )
        .await?;
    assert_eq!(bulk["items"].as_array().map(Vec::len), Some(2));
    let revision = &bulk["items"][0]["revision"];
    fixture
        .call(
            "delete_task",
            json!({"taskId": bulk["items"][0]["id"], "revision": revision}),
        )
        .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_connection_stays_inside_its_grant(pool: PgPool) -> TestResult {
    let mut fixture = Fixture::new(pool).await?;
    let inside = fixture.project("Launch inside").await?;
    let outside = fixture.project("Launch outside").await?;
    let hidden = fixture
        .call(
            "create_task",
            json!({"projectId": outside, "title": "Launch hidden"}),
        )
        .await?;
    let shown = fixture
        .call(
            "create_task",
            json!({"projectId": inside, "title": "Launch shown"}),
        )
        .await?;
    let shared = fixture
        .call(
            "create_label",
            json!({"name": "Shared", "color": [0, 0, 0]}),
        )
        .await?;
    let dependency = fixture
        .call(
            "add_dependency",
            json!({"blocker": {"projectId": inside}, "blocked": {"projectId": outside}}),
        )
        .await?;
    fixture
        .call("create_goal", json!({"title": "Launch goal"}))
        .await?;
    fixture.grant = McpGrant {
        projects: vec![inside],
        every_project: false,
        allow_destructive: true,
    };

    let (task, revision) = (&hidden["id"], &hidden["revision"]);
    for (name, arguments) in [
        ("get_project", json!({"projectId": outside})),
        ("list_tasks", json!({"projectId": outside})),
        ("list_views", json!({"projectId": outside})),
        ("list_labels", json!({"projectId": outside})),
        ("list_fields", json!({"projectId": outside})),
        ("list_dependencies", json!({"projectId": outside})),
        ("get_task", json!({"taskId": task})),
        ("get_task", json!({"taskId": Uuid::now_v7()})),
        ("list_comments", json!({"taskId": task})),
        ("list_attachments", json!({"taskId": task})),
        (
            "get_field_value",
            json!({"taskId": task, "fieldId": Uuid::now_v7()}),
        ),
        ("create_task", json!({"projectId": outside, "title": "No"})),
        (
            "update_task",
            json!({"taskId": task, "revision": revision, "title": "No"}),
        ),
        ("add_comment", json!({"taskId": task, "body": "No"})),
        (
            "assign_label",
            json!({"taskId": task, "labelId": shared["id"]}),
        ),
        (
            "create_label",
            json!({"projectId": outside, "name": "No", "color": [0, 0, 0]}),
        ),
        (
            "create_view",
            json!({"projectId": outside, "title": "No", "layout": "table"}),
        ),
        ("create_backup", json!({"projectIds": [inside, outside]})),
        (
            "add_dependency",
            json!({"blocker": {"taskId": shown["id"]}, "blocked": {"taskId": task}}),
        ),
        (
            "remove_dependency",
            json!({"dependencyId": dependency["id"], "revision": dependency["revision"]}),
        ),
        (
            "delete_project",
            json!({"projectId": outside, "revision": 1}),
        ),
        ("delete_task", json!({"taskId": task, "revision": revision})),
        (
            "update_tasks",
            json!({"projectId": outside, "tasks": [{"taskId": task, "revision": revision}], "status": "done"}),
        ),
    ] {
        let result = fixture.call(name, arguments).await;
        assert!(
            matches!(result, Err(CallError::OutOfReach)),
            "{name}: {result:?}"
        );
    }
    // A task from elsewhere cannot be reached through a granted project either.
    let smuggled = fixture
        .call(
            "update_tasks",
            json!({"projectId": inside, "tasks": [{"taskId": task, "revision": revision}], "status": "done"}),
        )
        .await;
    assert!(smuggled.is_err());

    let project = fixture
        .call("get_project", json!({"projectId": inside}))
        .await?;
    for (name, arguments) in [
        ("list_goals", json!({})),
        ("get_goal", json!({"goalId": Uuid::now_v7()})),
        ("create_goal", json!({"title": "No"})),
        ("create_project", json!({"title": "No"})),
        ("create_label", json!({"name": "No", "color": [0, 0, 0]})),
        (
            "delete_label",
            json!({"labelId": shared["id"], "revision": shared["revision"]}),
        ),
        (
            "update_project",
            json!({"projectId": inside, "revision": project["revision"], "goalId": null}),
        ),
    ] {
        let result = fixture.call(name, arguments).await;
        assert!(
            matches!(result, Err(CallError::EveryProject)),
            "{name}: {result:?}"
        );
    }

    for (name, arguments, expected) in [
        ("list_projects", json!({}), vec!["Launch inside"]),
        ("list_open_tasks", json!({}), vec!["Launch shown"]),
        (
            "search",
            json!({"text": "launch"}),
            vec!["Launch inside", "Launch shown"],
        ),
    ] {
        let found = fixture.call(name, arguments).await?;
        let mut titles = titles(&found);
        titles.sort_unstable();
        assert_eq!(titles, expected, "{name}");
    }
    fixture.call("create_backup", json!({})).await?;
    assert_eq!(
        *fixture.backups.0.lock().expect("backups"),
        [Some(vec![inside])]
    );

    // Another account's grant gives nothing of this account.
    let foreign = Toolbox {
        owner: fixture.other,
        ..fixture.toolbox()
    };
    let read = foreign
        .call(foreign.find("get_project")?, json!({"projectId": inside}))
        .await;
    assert!(matches!(read, Err(CallError::OutOfReach)));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn moves_tasks_and_copies_projects_within_reach(pool: PgPool) -> TestResult {
    let mut fixture = Fixture::new(pool).await?;
    let from = fixture.project("Launch").await?;
    let to = fixture.project("Later").await?;
    let hidden = id(&fixture
        .call("create_project", json!({"title": "Hidden"}))
        .await?);
    let task = fixture
        .call("create_task", json!({"projectId": from, "title": "Write"}))
        .await?;
    let subtask = fixture
        .call(
            "create_task",
            json!({"projectId": from, "parentTaskId": task["id"], "title": "Draft"}),
        )
        .await?;
    let place = |task: &Value, revision: i64, project: Uuid| json!({"taskId": task["id"], "revision": revision, "projectId": project});
    let out = fixture.call("move_task", place(&task, 2, hidden)).await;
    assert!(matches!(out, Err(CallError::OutOfReach)));
    let alone = fixture.call("move_task", place(&subtask, 1, to)).await;
    assert!(matches!(alone, Err(CallError::Arguments(_))));
    let moved = fixture.call("move_task", place(&task, 2, to)).await?;
    assert_eq!(moved["projectId"], json!(to));
    let read = fixture
        .call("get_task", json!({"taskId": subtask["id"]}))
        .await?;
    assert_eq!(read["projectId"], json!(to));

    let copy = json!({"projectId": to, "title": "Again", "includeTasks": true});
    let copied = fixture.call("copy_project", copy.clone()).await?;
    let copied = id(&copied);
    let place = fixture.grant.projects.binary_search(&copied);
    fixture
        .grant
        .projects
        .insert(place.expect_err("new project"), copied);
    let tasks = fixture
        .call("list_tasks", json!({"projectId": copied}))
        .await?;
    assert_eq!(titles(&tasks), ["Write"]);
    let unseen = json!({"projectId": hidden, "title": "Again"});
    let unseen = fixture.call("copy_project", unseen).await;
    assert!(matches!(unseen, Err(CallError::OutOfReach)));
    fixture.grant.every_project = false;
    let selected = fixture.call("copy_project", copy).await;
    assert!(matches!(selected, Err(CallError::EveryProject)));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn offers_only_permitted_tools_and_strict_arguments(pool: PgPool) -> TestResult {
    let mut fixture = Fixture::new(pool).await?;
    let project = fixture.project("Launch").await?;
    let offered = |toolbox: &Toolbox<'_>| -> Vec<Access> {
        toolbox.tools().map(|tool| tool.access).collect()
    };
    let full = fixture.toolbox();
    let deletion = full.find("delete_project")?;
    assert!(offered(&full).contains(&Access::Destructive));
    let read_only = Toolbox {
        writable: false,
        ..fixture.toolbox()
    };
    assert!(
        offered(&read_only)
            .iter()
            .all(|access| *access == Access::Read)
    );
    let arguments = json!({"projectId": project, "revision": 1});
    for toolbox in [
        read_only,
        Toolbox {
            grant: &McpGrant {
                allow_destructive: false,
                ..fixture.grant.clone()
            },
            ..fixture.toolbox()
        },
    ] {
        assert!(!offered(&toolbox).contains(&Access::Destructive));
        assert!(matches!(
            toolbox.find("delete_project"),
            Err(CallError::UnknownTool)
        ));
        let result = toolbox.call(deletion, arguments.clone()).await;
        assert!(matches!(result, Err(CallError::UnknownTool)));
    }

    for arguments in [
        json!({}),
        json!([project]),
        json!({"projectId": "invalid"}),
        json!({"projectId": project, "owner": fixture.other}),
        json!({"projectId": project, "limit": 0}),
        json!({"projectId": project, "limit": 51}),
        json!({"projectId": project, "limit": 1.5}),
        json!({"projectId": project, "offset": -1}),
        json!({"projectId": project, "offset": 10_001}),
    ] {
        let result = fixture.call("list_tasks", arguments.clone()).await;
        assert!(
            matches!(result, Err(CallError::Arguments(_))),
            "{arguments}"
        );
    }
    let filter = json!({"projectId": project, "filter": "status:unknown"});
    let error = fixture
        .call("list_tasks", filter)
        .await
        .expect_err("bad filter");
    assert_eq!(error.to_string(), "Choose Todo, In Progress or Done.");
    Ok(())
}
