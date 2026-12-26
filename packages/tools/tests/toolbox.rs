use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::mcp::{McpGrant, McpOutcome};
use milestones_core::domains::sharing::PersonNames;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentService, DomainResult, Edit, FieldType, IterationBatch,
    NewField, WorkScope,
};
use milestones_device::{Store, planning};
use milestones_middleware::People;
use milestones_tools::{
    Access, Answer, CallError, ChangeLog, Claimed, FileContent, Files, NewFile, Services, Step,
    Toolbox, catalog,
};
use serde_json::{Value, json};
use uuid::Uuid;

type TestResult = Result<(), milestones_core::BoxError>;

/// Keeps the steps of each change that can be undone.
#[derive(Default)]
struct Log(Mutex<HashMap<Uuid, Claimed>>);

#[async_trait]
impl ChangeLog for Log {
    async fn start(&self, _: &str, _: Option<Uuid>) -> DomainResult<Uuid> {
        Ok(Uuid::now_v7())
    }

    async fn finish(
        &self,
        change: Uuid,
        record: Option<Uuid>,
        _: McpOutcome,
        undo: Option<&[Step]>,
    ) -> DomainResult<()> {
        if let Some(steps) = undo {
            let mut log = self.0.lock().expect("log");
            let steps = steps.to_vec();
            log.insert(change, Claimed { record, steps });
        }
        Ok(())
    }

    async fn claim(&self, change: Uuid) -> DomainResult<Option<Claimed>> {
        Ok(self.0.lock().expect("log").get(&change).cloned())
    }

    async fn release(&self, _: Uuid) -> DomainResult<()> {
        Ok(())
    }
}

struct MemoryFiles {
    metadata: AttachmentService,
    contents: Mutex<HashMap<Uuid, Vec<u8>>>,
}

#[async_trait]
impl Files for MemoryFiles {
    async fn read(&self, attachment: &Attachment) -> DomainResult<Vec<u8>> {
        Ok(self.contents.lock().expect("files")[&attachment.file_id()].clone())
    }

    async fn add(
        &self,
        owner: Uuid,
        scope: WorkScope,
        file: NewFile,
        at: Timestamp,
    ) -> DomainResult<Attachment> {
        let fields = AttachmentFields {
            file_name: file.name,
            media_type: file.media_type,
            byte_size: file.bytes.len() as u64,
        };
        let item = self
            .metadata
            .create(owner, scope, Some(Uuid::now_v7()), at, fields)
            .await?;
        let mut contents = self.contents.lock().expect("files");
        contents.insert(item.file_id(), file.bytes);
        Ok(item)
    }
}

struct DisplayNames;

#[async_trait]
impl PersonNames for DisplayNames {
    async fn names(&self, accounts: &[Uuid]) -> DomainResult<BTreeMap<Uuid, String>> {
        Ok(accounts
            .iter()
            .map(|&id| (id, format!("Account {id}")))
            .collect())
    }
}

struct Fixture {
    called: RefCell<BTreeSet<&'static str>>,
    log: Log,
    owner: Uuid,
    other: Uuid,
    services: Services,
    grant: McpGrant,
}

impl Fixture {
    fn new() -> Self {
        let store = Store::default();
        let planning = planning(&store, People::new(Arc::new(store.clone())));
        let files = Arc::new(MemoryFiles {
            metadata: AttachmentService::new(Arc::new(store)),
            contents: Mutex::default(),
        });
        let services = Services {
            sharing: planning.sharing,
            people: Arc::new(DisplayNames),
            projects: planning.projects,
            goals: planning.goals,
            work: planning.work,
            dependencies: planning.dependencies,
            fields: planning.fields,
            views: planning.views,
            labels: planning.labels,
            search: planning.search,
            attachments: planning.attachments.map(|files| files.service),
            files: Some(files),
            taskies: planning.taskies,
        };
        Self {
            called: RefCell::default(),
            log: Log::default(),
            owner: Uuid::now_v7(),
            other: Uuid::now_v7(),
            services,
            grant: McpGrant {
                projects: Vec::new(),
                every_project: true,
                allow_destructive: true,
            },
        }
    }

    fn toolbox(&self) -> Toolbox<'_> {
        Toolbox {
            services: &self.services,
            owner: self.owner,
            grant: &self.grant,
            writable: true,
            now: Timestamp::now(),
            log: &self.log,
        }
    }

    async fn answer(&self, name: &str, arguments: Value) -> Result<Answer, CallError> {
        let toolbox = self.toolbox();
        let tool = toolbox.find(name)?;
        let answer = toolbox.call(tool, arguments).await?;
        self.called.borrow_mut().insert(tool.name);
        Ok(answer)
    }

    async fn call(&self, name: &str, arguments: Value) -> Result<Value, CallError> {
        Ok(self.answer(name, arguments).await?.record)
    }

    async fn undo(&self, change: &Value) -> Result<Value, CallError> {
        let id = &change["changeId"];
        assert!(id.is_string(), "cannot be undone: {change}");
        self.call("undo_change", json!({"changeId": id})).await
    }

    /// Create a project and grant it.
    async fn project(&mut self, title: &str) -> Result<Uuid, CallError> {
        let project = self.call("create_project", json!({"title": title})).await?;
        let id = id_of(&project);
        self.grant.projects.push(id);
        self.grant.projects.sort_unstable();
        Ok(id)
    }
}

fn id_of(record: &Value) -> Uuid {
    record["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("record ID")
}

/// The record alone, as a later read has it.
fn plain(mut record: Value) -> Value {
    if let Some(record) = record.as_object_mut() {
        record.remove("changeId");
    }
    record
}

fn titles(page: &Value) -> Vec<&str> {
    let items = page["items"].as_array().expect("items");
    items
        .iter()
        .filter_map(|item| item["title"].as_str())
        .collect()
}

// Keep each scenario runnable by name. The catalog check repeats the same fast, isolated
// scenarios so it also works on its own and never depends on test order or a shared log.
macro_rules! scenarios {
    ($($case:ident),+ $(,)?) => {
        mod cases {
            use super::{Fixture, TestResult};

            $(
                #[tokio::test]
                async fn $case() -> TestResult {
                    super::$case(&mut Fixture::new()).await
                }
            )+
        }

        #[tokio::test]
        async fn every_declared_tool_has_a_successful_call() -> TestResult {
            let mut called = BTreeSet::new();
            $({
                let mut fixture = Fixture::new();
                $case(&mut fixture).await?;
                called.extend(fixture.called.into_inner());
            })+
            let missing: Vec<_> = catalog().iter()
                .map(|tool| tool.name)
                .filter(|name| !called.contains(name))
                .collect();
            assert!(missing.is_empty(), "Tools without a successful call: {missing:?}");
            Ok(())
        }
    };
}

scenarios!(
    plans_a_goal_from_project_to_subtask,
    updating_a_goal_requires_the_current_revision_and_every_project,
    iterations_are_paged_within_the_granted_project,
    due_overviews_filter_before_pagination,
    blocked_tasks_need_a_visible_unfinished_predecessor,
    organizes_tasks_with_labels_fields_views_and_dependencies,
    a_connection_stays_inside_its_grant,
    moves_tasks_and_copies_projects_within_reach,
    offers_only_permitted_tools_and_strict_arguments,
    takes_changes_back_while_nothing_else_changed,
    reads_and_adds_files_and_links,
);

async fn plans_a_goal_from_project_to_subtask(fixture: &mut Fixture) -> TestResult {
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

    complete_task_with_subtask(fixture, project).await?;
    find_and_delete_goal(fixture, goal).await
}

async fn complete_task_with_subtask(fixture: &Fixture, project: Uuid) -> TestResult {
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
    Ok(())
}

async fn find_and_delete_goal(fixture: &Fixture, goal: Value) -> TestResult {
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
        .read_resource(&format!("milestones://goals/{}", id_of(&goal)))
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

async fn updating_a_goal_requires_the_current_revision_and_every_project(
    fixture: &mut Fixture,
) -> TestResult {
    let goal = fixture
        .call("create_goal", json!({"title":"Release"}))
        .await?;
    let mut edit = json!({"goalId":goal["id"], "revision":goal["revision"], "title":"Publish", "description":"Ready"});
    let updated = fixture.call("update_goal", edit.clone()).await?;
    assert_eq!(updated["id"], goal["id"]);
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["description"], "Ready");
    edit["title"] = json!("Overwritten");
    let stale = fixture.call("update_goal", edit.clone()).await;
    assert!(matches!(stale, Err(CallError::Domain(error)) if error.code() == "STALE_REVISION"));
    fixture.grant.every_project = false;
    edit["revision"] = updated["revision"].clone();
    assert!(matches!(
        fixture.call("update_goal", edit).await,
        Err(CallError::EveryProject)
    ));
    fixture.grant.every_project = true;
    assert_eq!(
        titles(&fixture.call("list_goals", json!({})).await?),
        ["Publish"]
    );
    Ok(())
}

async fn iterations_are_paged_within_the_granted_project(fixture: &mut Fixture) -> TestResult {
    let project = fixture.project("Launch").await?;
    let project_edit = Edit {
        owner: fixture.owner,
        actor: fixture.owner,
        id: project,
        expected_revision: 1,
        at: Timestamp::now(),
    };
    let fields = &fixture.services.fields;
    let field = fields
        .create(
            project_edit,
            NewField {
                title: "Sprint".into(),
                field_type: FieldType::Iteration,
                unit: None,
                order: None,
            },
        )
        .await?;
    let (_, iterations) = fields
        .append_iterations(
            project,
            Edit {
                id: field.id(),
                expected_revision: field.record().revision(),
                ..project_edit
            },
            IterationBatch {
                first_date: "2030-01-07".parse()?,
                duration_days: 5,
                count: 2,
                break_days: 2,
            },
        )
        .await?;
    let mut input = json!({"projectId":project, "fieldId":field.id(), "limit":1});
    let first = fixture.call("list_iterations", input.clone()).await?;
    assert_eq!(first["items"][0]["id"], json!(iterations[0].id));
    assert_eq!(first["items"][0]["start"], "2030-01-07");
    assert_eq!(first["items"][0]["end"], "2030-01-11");
    assert_eq!(first["nextOffset"], 1);
    input["offset"] = first["nextOffset"].clone();
    let last = fixture.call("list_iterations", input.clone()).await?;
    assert_eq!(last["items"][0]["id"], json!(iterations[1].id));
    assert_eq!(last["items"][0]["start"], "2030-01-14");
    assert!(last["nextOffset"].is_null());
    fixture.grant.every_project = false;
    fixture.grant.projects.clear();
    assert!(matches!(
        fixture.call("list_iterations", input).await,
        Err(CallError::OutOfReach)
    ));
    Ok(())
}

async fn organizes_tasks_with_labels_fields_views_and_dependencies(
    fixture: &mut Fixture,
) -> TestResult {
    let project = fixture.project("Launch").await?;
    let task = |title: &'static str, start: &'static str, end: &'static str| json!({"projectId": project, "title": title, "start": start, "end": end});
    let first = fixture
        .call("create_task", task("First", "2027-01-01", "2027-01-10"))
        .await?;
    let second = fixture
        .call("create_task", task("Second", "2027-01-05", "2027-01-20"))
        .await?;

    assign_and_remove_label(fixture, project, &first).await?;
    check_schedule_warning(fixture, project, &first, &second).await?;
    set_budget_field(fixture, project, &second).await?;
    run_filtered_view(fixture, project).await?;
    comment_and_complete_tasks(fixture, project, first, second).await
}

async fn assign_and_remove_label(fixture: &Fixture, project: Uuid, first: &Value) -> TestResult {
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
    let assigned = fixture
        .call(
            "assign_label",
            json!({"taskId": first["id"], "labelId": label["id"]}),
        )
        .await?;
    let labels = fixture
        .call("list_labels", json!({"projectId": project}))
        .await?;
    assert_eq!(labels["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(labels["items"][0]["id"], label["id"]);
    let read = fixture
        .call("get_task", json!({"taskId": first["id"]}))
        .await?;
    let assigned = plain(assigned);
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
    Ok(())
}

async fn check_schedule_warning(
    fixture: &Fixture,
    project: Uuid,
    first: &Value,
    second: &Value,
) -> TestResult {
    let dependency = fixture
        .call(
            "add_dependency",
            json!({"blocker": {"taskId": first["id"]}, "blocked": {"taskId": second["id"]}}),
        )
        .await?;
    let listed = fixture
        .call("list_dependencies", json!({"projectId": project}))
        .await?;
    let dependency = plain(dependency);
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
    Ok(())
}

async fn set_budget_field(fixture: &Fixture, project: Uuid, second: &Value) -> TestResult {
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
    Ok(())
}

async fn run_filtered_view(fixture: &Fixture, project: Uuid) -> TestResult {
    let view = fixture
        .call(
            "create_view",
            json!({"projectId": project, "title": "Late", "layout": "table", "filter": "due:>2027-01-15"}),
        )
        .await?;
    let views = fixture
        .call("list_views", json!({"projectId":project}))
        .await?;
    assert!(titles(&views).contains(&"Late"));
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
    Ok(())
}

async fn comment_and_complete_tasks(
    fixture: &Fixture,
    project: Uuid,
    first: Value,
    second: Value,
) -> TestResult {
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

async fn a_connection_stays_inside_its_grant(fixture: &mut Fixture) -> TestResult {
    let inside = fixture.project("Launch inside").await?;
    let outside = fixture.project("Launch orchard outside").await?;
    let hidden = fixture
        .call(
            "create_task",
            json!({"projectId": outside, "title": "Launch orchard hidden"}),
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

    check_whole_account_restrictions(fixture, inside, &shared).await?;
    check_scoped_results(fixture, inside).await
}

async fn check_whole_account_restrictions(
    fixture: &Fixture,
    inside: Uuid,
    shared: &Value,
) -> TestResult {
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
    Ok(())
}

async fn check_scoped_results(fixture: &Fixture, inside: Uuid) -> TestResult {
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
    let hidden = fixture
        .call("search", json!({"text": "orchard", "limit": 1}))
        .await?;
    let absent = fixture
        .call("search", json!({"text": "unmatched", "limit": 1}))
        .await?;
    assert_eq!(hidden, absent);
    assert_eq!(hidden, json!({"items": [], "nextOffset": null}));

    for name in ["list_projects", "list_open_tasks"] {
        let page = fixture.call(name, json!({"limit": 1})).await?;
        assert_eq!(page["items"].as_array().map(Vec::len), Some(1), "{name}");
        assert_eq!(page["nextOffset"], Value::Null, "{name}");
    }

    for removed in ["create_backup", "get_backup"] {
        assert!(matches!(
            fixture.toolbox().find(removed),
            Err(CallError::UnknownTool)
        ));
    }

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

async fn moves_tasks_and_copies_projects_within_reach(fixture: &mut Fixture) -> TestResult {
    let from = fixture.project("Launch").await?;
    let to = fixture.project("Later").await?;
    let hidden = id_of(
        &fixture
            .call("create_project", json!({"title": "Hidden"}))
            .await?,
    );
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
    let copied = id_of(&copied);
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

async fn offers_only_permitted_tools_and_strict_arguments(fixture: &mut Fixture) -> TestResult {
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

    fixture.call("delete_project", arguments).await?;
    let gone = fixture
        .call("get_project", json!({"projectId":project}))
        .await;
    assert!(matches!(gone, Err(CallError::OutOfReach)));
    Ok(())
}

async fn takes_changes_back_while_nothing_else_changed(fixture: &mut Fixture) -> TestResult {
    let home = fixture.project("Home").await?;
    let away = fixture.project("Away").await?;
    // Undoing a creation needs no access to the delete tools.
    fixture.grant.allow_destructive = false;
    let task = fixture
        .call(
            "create_task",
            json!({"projectId": home, "title": "Paint", "estimate": 3}),
        )
        .await?;
    undo_task_changes(fixture, home, away, task).await?;
    undo_project_creation(fixture, home).await
}

async fn undo_task_changes(fixture: &Fixture, home: Uuid, away: Uuid, task: Value) -> TestResult {
    let id = task["id"].clone();
    let read = || fixture.call("get_task", json!({"taskId": id}));

    let edit = json!({
        "taskId": id, "revision": task["revision"], "title": "Paint it", "estimate": null, "status": "done",
    });
    let changed = fixture.call("update_task", edit).await?;
    let undone = fixture.undo(&changed).await?;
    assert_eq!(undone["skipped"], 0);
    let back = read().await?;
    assert_eq!(
        (&back["title"], &back["estimate"], &back["status"]),
        (&json!("Paint"), &task["estimate"], &json!("todo"))
    );

    let moved = fixture
        .call(
            "move_task",
            json!({"taskId": id, "revision": back["revision"], "projectId": away}),
        )
        .await?;
    fixture.undo(&moved).await?;
    let back = read().await?;
    assert_eq!(back["projectId"], json!(home));

    let label = fixture
        .call(
            "create_label",
            json!({"projectId": home, "name": "Docs", "color": [1, 2, 3]}),
        )
        .await?;
    let assigned = fixture
        .call(
            "assign_label",
            json!({"taskId": id, "labelId": label["id"]}),
        )
        .await?;
    let removal = json!({
        "taskId": id, "assignmentId": assigned["id"], "revision": assigned["revision"],
    });
    let removed = fixture.call("unassign_label", removal).await?;
    fixture.undo(&removed).await?;
    assert_eq!(read().await?["labels"][0]["labelId"], label["id"]);

    // A later edit wins over the undo.
    let current = read().await?;
    let edit =
        |revision: &Value, title: &str| json!({"taskId": id, "revision": revision, "title": title});
    let first = fixture
        .call("update_task", edit(&current["revision"], "First"))
        .await?;
    fixture
        .call("update_task", edit(&first["revision"], "Second"))
        .await?;
    fixture.undo(&first).await.expect_err("changed since");
    assert_eq!(read().await?["title"], "Second");
    Ok(())
}

async fn undo_project_creation(fixture: &mut Fixture, home: Uuid) -> TestResult {
    let copy = |title: &str| json!({"projectId": home, "title": title, "includeTasks": true});
    let copied = fixture.call("copy_project", copy("Copy")).await?;
    fixture.grant.projects.push(id_of(&copied));
    fixture.grant.projects.sort_unstable();
    fixture.undo(&copied).await?;
    let copied = fixture.call("copy_project", copy("Copy")).await?;
    fixture.grant.projects.push(id_of(&copied));
    fixture.grant.projects.sort_unstable();
    let tasks = fixture
        .call("list_tasks", json!({"projectId": copied["id"]}))
        .await?;
    fixture
        .call(
            "add_comment",
            json!({"taskId": tasks["items"][0]["id"], "body": "Mine"}),
        )
        .await?;
    fixture.undo(&copied).await.expect_err("used since");

    // New work in a project or goal keeps it.
    let created = fixture
        .call("create_project", json!({"title": "Used"}))
        .await?;
    fixture.grant.projects.push(id_of(&created));
    fixture.grant.projects.sort_unstable();
    fixture
        .call(
            "create_task",
            json!({"projectId": created["id"], "title": "Work"}),
        )
        .await?;
    fixture.undo(&created).await.expect_err("has a task");
    Ok(())
}

async fn reads_and_adds_files_and_links(fixture: &mut Fixture) -> TestResult {
    let project = fixture.project("Launch").await?;
    let task = fixture
        .call(
            "create_task",
            json!({"projectId": project, "title": "Notes"}),
        )
        .await?;
    let id = &task["id"];
    check_task_attachments(fixture, id).await?;
    let link = link_task_and_undo(fixture, project, id).await?;
    unlink_with_project_access(fixture, project, id, link).await
}

async fn check_task_attachments(fixture: &Fixture, id: &Value) -> TestResult {
    let add = |name: &str, key: &str, content: &str| {
        let mut input = json!({"taskId": id, "fileName": name});
        input[key] = json!(content);
        fixture.call("add_attachment", input)
    };
    let text = add("notes.md", "text", "# Notes").await?;
    // The bytes decide, not the declared type or the name.
    let image = add("photo.txt", "base64", "iVBORw0KGgo=").await?;
    let data = add("data", "base64", "/wA=").await?;
    for input in [
        json!({"taskId": id, "fileName": "a"}),
        json!({"taskId": id, "fileName": "a", "text": "a", "base64": "YQ=="}),
        json!({"taskId": id, "fileName": "a", "base64": "?"}),
        json!({"taskId": id, "fileName": "a", "text": "a".repeat(1024 * 1024 + 1)}),
    ] {
        let refused = fixture.call("add_attachment", input).await;
        assert!(matches!(refused, Err(CallError::Arguments(_))));
    }
    let mut files = Vec::new();
    for item in [&text, &image, &data] {
        let input = json!({"taskId": id, "attachmentId": item["id"]});
        let answer = fixture.answer("read_attachment", input).await?;
        files.extend(answer.file);
    }
    assert!(matches!(&files[0], FileContent::Text(text) if text == "# Notes"));
    assert!(
        matches!(&files[1], FileContent::Image { media_type, .. } if media_type == "image/png")
    );
    assert!(matches!(&files[2], FileContent::Other { bytes, .. } if bytes == &[0xFF, 0]));
    Ok(())
}

async fn link_task_and_undo(
    fixture: &Fixture,
    project: Uuid,
    id: &Value,
) -> Result<Value, CallError> {
    let task = fixture.call("get_task", json!({"taskId": id})).await?;
    let link = json!({
        "taskId": id, "revision": task["revision"], "app": "taskies",
        "server": "https://tasks.example.com", "id": "018d0000-0000-7000-8000-000000000001",
    });
    let linked = fixture.call("link_task", link.clone()).await?;
    let listed = fixture
        .call("list_taskies_links", json!({"projectId": project}))
        .await?;
    assert_eq!(listed["items"][0]["taskId"], *id);
    assert_eq!(listed["items"][0]["server"], "https://tasks.example.com");
    assert_eq!(listed["items"][0]["lastChangeAt"], Value::Null);
    fixture.undo(&linked).await?;
    let listed = fixture
        .call("list_taskies_links", json!({"projectId": project}))
        .await?;
    assert_eq!(listed["items"], json!([]));
    Ok(link)
}

async fn unlink_with_project_access(
    fixture: &mut Fixture,
    project: Uuid,
    id: &Value,
    link: Value,
) -> TestResult {
    let mut unlink = link;
    let task = fixture.call("get_task", json!({"taskId":id})).await?;
    unlink["revision"] = task["revision"].clone();
    let linked = fixture.call("link_task", unlink.clone()).await?;
    unlink["revision"] = linked["revision"].clone();
    fixture.grant.every_project = false;
    fixture.grant.projects.clear();
    assert!(matches!(
        fixture.call("unlink_task", unlink.clone()).await,
        Err(CallError::OutOfReach)
    ));
    fixture.grant.projects.push(project);
    let links = async || {
        fixture
            .call("list_taskies_links", json!({"projectId":project}))
            .await
    };
    assert_eq!(links().await?["items"][0]["taskId"], *id);
    let unlinked = fixture.call("unlink_task", unlink).await?;
    assert_eq!(unlinked["id"], *id);
    assert_eq!(links().await?["items"], json!([]));
    fixture.undo(&unlinked).await?;
    assert_eq!(links().await?["items"][0]["taskId"], *id);
    Ok(())
}

async fn due_overviews_filter_before_pagination(fixture: &mut Fixture) -> TestResult {
    let project = fixture.project("Launch").await?;
    let hidden = fixture.project("Other").await?;
    let archived = fixture.project("Closed").await?;
    for (id, title, end, status) in [
        (project, "Today", "2030-03-01", "todo"),
        (project, "Last", "2030-03-07", "inProgress"),
        (project, "Later", "2030-03-08", "todo"),
        (project, "Finished", "2030-03-01", "done"),
        (hidden, "Secret", "2030-03-02", "todo"),
        (archived, "Archived", "2030-03-03", "todo"),
    ] {
        fixture
            .call(
                "create_task",
                json!({
                    "projectId":id, "title":title, "end":end, "status":status
                }),
            )
            .await?;
    }
    let old = fixture
        .call("get_project", json!({"projectId":archived}))
        .await?;
    fixture
        .call(
            "update_project",
            json!({
                "projectId":archived, "revision":old["revision"], "archived":true
            }),
        )
        .await?;
    let count = milestones_core::DEFAULT_PAGE_SIZE;
    for i in 0..=count {
        fixture
            .call(
                "create_task",
                json!({
                    "projectId":project, "title":format!("Late {i}"), "end":"2030-02-28"
                }),
            )
            .await?;
    }
    fixture.grant.every_project = false;
    fixture.grant.projects.retain(|id| *id != hidden);
    let mut toolbox = fixture.toolbox();
    toolbox.now = "2030-03-01T23:59:59Z".parse()?;
    let week = toolbox.read_resource("milestones://this-week").await?;
    assert_eq!(titles(&week), ["Today", "Last"]);
    assert!(week["nextOffset"].is_null());
    let first = toolbox.read_resource("milestones://overdue").await?;
    assert_eq!(titles(&first).len(), count as usize);
    assert_eq!(first["nextOffset"], count);
    let uri = format!("milestones://overdue?offset={count}");
    let last = toolbox.read_resource(&uri).await?;
    assert_eq!(titles(&last).len(), 1);
    assert!(!titles(&first).contains(&titles(&last)[0]));
    assert!(last["nextOffset"].is_null());
    for uri in [
        "milestones://this-week?offset=10001",
        "milestones://overdue?offset=-1",
        "milestones://blocked?offset=1&projectId=other",
    ] {
        assert!(toolbox.read_resource(uri).await.is_err(), "{uri}");
    }
    Ok(())
}

async fn blocked_tasks_need_a_visible_unfinished_predecessor(fixture: &mut Fixture) -> TestResult {
    let project = fixture.project("Launch").await?;
    let other = fixture.project("Supplier").await?;
    let task = async |id, title: &str| {
        fixture
            .call("create_task", json!({"projectId":id, "title":title}))
            .await
    };
    let blocker = task(other, "Review").await?;
    let blocked = task(project, "Publish").await?;
    let internal = task(project, "Prepare").await?;
    let edge = async |before: &Value, after: &Value| {
        fixture
            .call(
                "add_dependency",
                json!({
                    "blocker":{"taskId":before["id"]}, "blocked":{"taskId":after["id"]}
                }),
            )
            .await
    };
    edge(&blocker, &blocked).await?;
    let local = edge(&internal, &blocked).await?;
    let uri = "milestones://blocked";
    // Multiple unfinished predecessors, with no dates, yield one task.
    let all = fixture.toolbox().read_resource(uri).await?;
    assert_eq!(titles(&all), ["Publish"]);
    fixture
        .call(
            "remove_dependency",
            json!({
                "dependencyId":local["id"], "revision":local["revision"]
            }),
        )
        .await?;
    fixture.grant.every_project = false;
    fixture.grant.projects = vec![project];
    assert_eq!(
        fixture.toolbox().read_resource(uri).await?["items"],
        json!([])
    );
    fixture.grant.projects = vec![other];
    assert_eq!(
        fixture.toolbox().read_resource(uri).await?["items"],
        json!([])
    );
    fixture.grant.projects.push(project);
    fixture.grant.projects.sort_unstable();
    assert_eq!(
        titles(&fixture.toolbox().read_resource(uri).await?),
        ["Publish"]
    );
    fixture
        .call(
            "update_task",
            json!({
                "taskId":blocker["id"], "revision":blocker["revision"], "status":"done"
            }),
        )
        .await?;
    assert_eq!(
        fixture.toolbox().read_resource(uri).await?["items"],
        json!([])
    );
    Ok(())
}
