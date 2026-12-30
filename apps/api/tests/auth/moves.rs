//! Moving a task to another project, and copying a project as a template.

#[path = "moves/bulk.rs"]
mod bulk;

use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::backups::preview_after;
use crate::data;
use crate::encrypted::{line, start};
use crate::resources::{Client, FIRST, failure, sessions};
use crate::sharing::{account, join};
use crate::tasks::project;

/// Writes with the current revision of `parent`, and returns the answer.
async fn write(client: &Client<'_>, method: &str, parent: &str, path: &str, body: Value) -> Value {
    let current = client.get(parent).await;
    let tag = current.headers[ETAG].to_str().expect("ETag");
    let reply = client.write(method, path, Some(tag), body).await;
    assert!(reply.status.is_success(), "{path}: {}", reply.body);
    reply.body["data"].clone()
}

fn id(record: &Value) -> &str {
    record["id"].as_str().expect("record ID")
}

fn project_id(url: &str) -> &str {
    url.rsplit('/').next().expect("project ID")
}

async fn label(client: &Client<'_>, project: Option<&str>, name: &str) -> String {
    let mut body = json!({"name":name,"color":[1,2,3]});
    if let Some(project) = project {
        body["projectId"] = json!(project);
    }
    let reply = client.write("POST", "/api/v1/labels", None, body).await;
    data(&reply.body, "id").to_owned()
}

async fn assign(client: &Client<'_>, task: &str, label: &str) {
    let path = format!("{task}/label-assignments");
    let reply = client
        .write("POST", &path, None, json!({"labelId":label}))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
}

async fn labels(client: &Client<'_>, task: &str) -> Vec<String> {
    let reply = client.get(&format!("{task}/label-assignments")).await.body;
    let items = reply["items"].as_array().expect("assignments");
    items
        .iter()
        .map(|item| item["labelId"].as_str().expect("label ID").to_owned())
        .collect()
}

async fn select_field(client: &Client<'_>, project: &str) -> (Value, Value) {
    let fields = format!("{project}/fields");
    let body = json!({"title":"Stage","type":"singleSelect"});
    let field = write(client, "POST", project, &fields, body).await;
    let field_url = format!("{fields}/{}", id(&field));
    let option = json!({"name":"Review","color":[1,2,3],"description":""});
    let options = format!("{field_url}/options");
    let body = json!({"options":[option]});
    let options = write(client, "PUT", &field_url, &options, body).await;
    (field, options["options"][0].clone())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_task_moves_with_what_belongs_to_it(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor) = (client(&user), client(&root));
    let (from, to) = (project(&owner).await, project(&owner).await);
    join(&owner, &editor, &from, "root", "editor").await;

    let tasks = format!("{from}/tasks");
    let body = json!({"title":"Plant","status":"done"});
    let task = write(&owner, "POST", &from, &tasks, body).await;
    let other = write(&owner, "POST", &from, &tasks, json!({"title":"Water"})).await;
    let old = format!("{tasks}/{}", id(&task));
    let new = format!("{to}/tasks/{}", id(&task));
    let steps = format!("{old}/subtasks");
    let step = write(&owner, "POST", &old, &steps, json!({"title":"Dig"})).await;
    let old_step = format!("{steps}/{}", id(&step));
    let new_step = format!("{new}/subtasks/{}", id(&step));

    let shared = label(&owner, None, "Shared").await;
    let own = label(&owner, Some(project_id(&from)), "Own").await;
    for task in [&old, &old_step] {
        assign(&owner, task, &shared).await;
        assign(&owner, task, &own).await;
        let path = format!("{task}/assignees");
        let people = json!({"accountIds":[account(&root)]});
        write(&owner, "PUT", task, &path, people).await;
    }
    let comment = json!({"body":"Mind the roots"});
    let comments = format!("{old}/comments");
    let posted = editor.write("POST", &comments, None, comment).await;
    assert_eq!(posted.status, StatusCode::CREATED);
    let dependency = json!({
        "blocker":{"kind":"task","projectId":project_id(&from),"taskId":id(&task)},
        "blocked":{"kind":"task","projectId":project_id(&from),"taskId":id(&other)}
    });
    let created = owner
        .write("POST", "/api/v1/dependencies", None, dependency)
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let (field, option) = select_field(&owner, &from).await;
    let current = owner.get(&old).await;
    let tag = current.headers[ETAG].to_str().expect("ETag").to_owned();
    let value = json!({"type":"singleSelect","value":option["id"]});
    let path = format!("{old}/fields/{}", id(&field));
    let valued = owner.write_value("PUT", &path, &tag, "2", value).await;
    assert!(valued.status.is_success(), "{}", valued.body);

    // Only the owner of both projects moves tasks, and only to another project that is active.
    let action = format!("{old}/move");
    let body = json!({"projectId":project_id(&to)});
    let refused = editor
        .write("POST", &action, Some(FIRST), body.clone())
        .await;
    failure(&refused, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    let foreign = project(&editor).await;
    let current = owner.get(&old).await;
    let tag = current.headers[ETAG].to_str().expect("ETag").to_owned();
    for (target, status, code) in [
        (&foreign, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND"),
        (&from, StatusCode::BAD_REQUEST, "VALIDATION_ERROR"),
    ] {
        let body = json!({"projectId":project_id(target)});
        let reply = owner.write("POST", &action, Some(&tag), body).await;
        failure(&reply, status, code);
    }
    let stale = owner
        .write("POST", &action, Some(FIRST), body.clone())
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    write(&owner, "PATCH", &to, &to, json!({"archived":true})).await;
    let archived = owner.write("POST", &action, Some(&tag), body.clone()).await;
    failure(
        &archived,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PROJECT_ARCHIVED",
    );
    write(&owner, "PATCH", &to, &to, json!({"archived":false})).await;

    let moved = write(&owner, "POST", &old, &action, body).await;
    assert_eq!(moved["projectId"], project_id(&to));
    assert_eq!(moved["assignees"], json!([]));
    assert_eq!(owner.get(&new).await.body["data"], moved);
    let moved_step = owner.get(&new_step).await;
    assert_eq!(moved_step.body["data"]["title"], "Dig");
    assert_eq!(moved_step.body["data"]["assignees"], json!([]));
    for (gone, task) in [(&old, &new), (&old_step, &new_step)] {
        let reply = owner.get(gone).await;
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
        assert_eq!(labels(&owner, task).await, [shared.as_str()]);
        let activity = owner.get(&format!("{task}/activity")).await.body;
        let last = activity["items"].as_array().and_then(|items| items.last());
        let last = last.expect("activity");
        assert_eq!(last["changedFields"], json!(["projectId"]));
    }
    let comments = owner.get(&format!("{new}/comments")).await.body;
    assert_eq!(comments["items"][0]["body"], "Mind the roots");
    let dependencies = owner.get("/api/v1/dependencies").await.body;
    assert_eq!(dependencies["total"], 1);
    // Both tasks can still change, and so can the project that lost its task.
    write(
        &owner,
        "PATCH",
        &new_step,
        &new_step,
        json!({"title":"Dig deep"}),
    )
    .await;
    write(&owner, "PATCH", &new, &new, json!({"title":"Plant trees"})).await;
    let path = format!("{from}/fields/{}/impact", id(&field));
    assert_eq!(owner.get(&path).await.body["data"]["taskCount"], 0);
    let action = format!("{new}/move");
    let back = json!({"projectId":project_id(&from),"confirmSharing":true});
    let back = write(&owner, "POST", &new, &action, back).await;
    assert_eq!(back["title"], "Plant trees");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_project_is_copied_with_and_without_its_tasks(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, other) = (client(&user), client(&root));
    let source = project(&owner).await;
    let look = json!({"description":"Beds","icon":"🌱","color":[1,2,3],"readme":"# How","start":"2028-01-01"});
    let privacy = |url: &str| format!("/api/v1/ai/projects/{}/privacy", project_id(url));
    let excluded = json!({"excluded":true});
    let saved = owner
        .write("PUT", &privacy(&source), None, excluded.clone())
        .await;
    assert_eq!(saved.status, StatusCode::OK);
    write(&owner, "PATCH", &source, &source, look).await;
    let (field, option) = select_field(&owner, &source).await;
    let own = label(&owner, Some(project_id(&source)), "Own").await;
    let shared = label(&owner, None, "Shared").await;
    let views = format!("{source}/views");
    let listed = owner.get(&views).await.body;
    for view in &listed["items"].as_array().expect("views")[1..] {
        let path = format!("{views}/{}", id(view));
        write(&owner, "DELETE", &path, &path, Value::Null).await;
    }
    let body = json!({"title":"Flow","layout":"board","filter":"is:open"});
    let board = write(&owner, "POST", &source, &views, body).await;
    let board_url = format!("{views}/{}", id(&board));
    let column = json!({
        "boardColumnFieldId":id(&field),"visibleFieldIds":[id(&field)],"boardSwimlane":"priority"
    });
    write(&owner, "PATCH", &board_url, &board_url, column).await;
    let path = format!("{board_url}/wip-limits");
    let limit = json!({"lane":{"kind":"singleSelect","id":option["id"]},"maxItems":3});
    let limits = json!({"limits":[limit]});
    write(&owner, "PUT", &board_url, &path, limits).await;
    let tasks = format!("{source}/tasks");
    let body =
        json!({"title":"Plant","status":"done","priority":"high","estimate":3,"end":"2028-02-01"});
    let task = write(&owner, "POST", &source, &tasks, body).await;
    let task_url = format!("{tasks}/{}", id(&task));
    let steps = format!("{task_url}/subtasks");
    write(&owner, "POST", &task_url, &steps, json!({"title":"Dig"})).await;
    assign(&owner, &task_url, &own).await;
    assign(&owner, &task_url, &shared).await;

    let action = format!("{source}/copy");
    let copy = |tasks: bool| json!({"title":"Orchard","includeTasks":tasks,"end":"2029-01-01"});
    let foreign = other.write("POST", &action, None, copy(true)).await;
    failure(&foreign, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    let untitled = json!({"title":" ","includeTasks":true});
    let untitled = owner.write("POST", &action, None, untitled).await;
    failure(&untitled, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");

    let plain = owner.write("POST", &action, None, copy(false)).await;
    assert_eq!(plain.status, StatusCode::CREATED, "{}", plain.body);
    let (device, _) = start(&line(&router, &user, false), &user).await;
    let preview = preview_after(&device, "copying a project without tasks").await;
    assert_eq!(
        (preview.projects, preview.tasks, preview.subtasks),
        (2, 1, 1)
    );
    let plain = plain.headers[LOCATION].to_str().expect("project URL");
    assert_eq!(owner.get(&privacy(plain)).await.body["data"], excluded);
    let listed = owner.get(&format!("{plain}/tasks")).await.body;
    assert_eq!(listed["total"], 0);

    let created = owner.write("POST", &action, None, copy(true)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let preview = preview_after(&device, "copying a project with tasks").await;
    assert_eq!(
        (preview.projects, preview.tasks, preview.subtasks),
        (3, 2, 2)
    );
    let copied = &created.body["data"];
    assert_eq!(
        [
            &copied["title"],
            &copied["description"],
            &copied["icon"],
            &copied["readme"]
        ],
        ["Orchard", "Beds", "🌱", "# How"]
    );
    assert_eq!(
        [&copied["start"], &copied["end"]],
        [&Value::Null, &json!("2029-01-01")]
    );
    let target = created.headers[LOCATION].to_str().expect("project URL");
    assert_eq!(owner.get(&privacy(target)).await.body["data"], excluded);
    assert_ne!(target, source);

    let fields = owner.get(&format!("{target}/fields")).await.body;
    assert_eq!(fields["items"][0]["title"], "Stage");
    let new_field = id(&fields["items"][0]);
    assert_ne!(new_field, id(&field));
    let options = owner
        .get(&format!("{target}/fields/{new_field}/options"))
        .await
        .body;
    let new_option = &options["data"]["options"][0];
    assert_eq!(new_option["name"], "Review");
    let views = owner.get(&format!("{target}/views")).await.body;
    let titles: Vec<_> = views["items"]
        .as_array()
        .expect("views")
        .iter()
        .map(|view| view["title"].as_str().expect("title"))
        .collect();
    assert_eq!(titles, ["Table", "Flow"]);
    let board = &views["items"][1];
    assert_eq!(board["filter"], "is:open");
    assert_eq!(board["boardColumnFieldId"], new_field);
    assert_eq!(board["visibleFieldIds"], json!([new_field]));
    assert_eq!(board["boardSwimlane"], "priority");
    let limits = owner
        .get(&format!("{target}/views/{}/wip-limits", id(board)))
        .await
        .body;
    assert_eq!(limits["items"][0]["maxItems"], 3, "{limits}");
    assert_eq!(limits["items"][0]["lane"]["id"], new_option["id"]);

    let listed = owner.get(&format!("{target}/tasks")).await.body;
    assert_eq!(listed["total"], 1);
    let task = &listed["items"][0];
    assert_eq!(
        [&task["title"], &task["status"], &task["priority"]],
        ["Plant", "todo", "high"]
    );
    assert_eq!(
        [&task["estimate"], &task["end"]],
        [&json!(3.0), &Value::Null]
    );
    let task_url = format!("{target}/tasks/{}", id(task));
    let steps = owner.get(&format!("{task_url}/subtasks")).await.body;
    assert_eq!(steps["items"][0]["title"], "Dig");
    let assigned = labels(&owner, &task_url).await;
    assert_eq!(assigned.len(), 2);
    assert!(assigned.contains(&shared) && !assigned.contains(&own));
}
