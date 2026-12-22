use axum::http::StatusCode;
use axum::http::header::ETAG;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::comments::task;
use crate::resources::{Client, FIRST, failure, sessions};
use crate::sharing::{account, join};
use crate::{Reply, data, register};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn tasks_and_subtasks_are_assigned_to_people_in_the_project(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "reviewer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, viewer) = (client(&user), client(&root), client(&other));
    let (_, project, task_id) = task(&owner, "Launch").await;
    let url = format!("{project}/tasks/{task_id}");
    let assignees = format!("{url}/assignees");
    let people = |sessions: &[&Value]| {
        let mut ids: Vec<&str> = sessions.iter().map(|session| account(session)).collect();
        ids.sort_unstable();
        json!(ids)
    };
    let body = |sessions: &[&Value]| json!({"accountIds": people(sessions)});

    // Nobody outside the project, nor someone with an open invitation.
    let refused = |reply| failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    refused(
        owner
            .write("PUT", &assignees, Some(FIRST), body(&[&root]))
            .await,
    );
    join(&owner, &editor, &project, "root", "editor").await;
    let invited = json!({"account":"reviewer","role":"viewer"});
    owner
        .write("POST", &format!("{project}/members"), None, invited)
        .await;
    refused(
        owner
            .write("PUT", &assignees, Some(FIRST), body(&[&other]))
            .await,
    );
    let accept = viewer.get("/api/v1/invitations").await.body["items"][0]["id"]
        .as_str()
        .map(|id| format!("/api/v1/invitations/{id}/accept"))
        .expect("invitation");
    viewer.write("POST", &accept, None, Value::Null).await;

    // Editors assign anyone in the project, the owner and viewers included.
    failure(
        &viewer
            .write("PUT", &assignees, Some(FIRST), body(&[&other]))
            .await,
        StatusCode::FORBIDDEN,
        "FORBIDDEN",
    );
    let everyone = [&user, &root, &other];
    let assigned = editor
        .write("PUT", &assignees, Some(FIRST), body(&everyone))
        .await;
    assert_eq!(assigned.status, StatusCode::OK, "{}", assigned.body);
    assert_eq!(assigned.headers[ETAG], "\"2\"");
    assert_eq!(assigned.body["data"]["assignees"], people(&everyone));
    failure(
        &editor
            .write("PUT", &assignees, Some(FIRST), body(&[]))
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    let same = editor
        .write("PUT", &assignees, Some("\"2\""), body(&everyone))
        .await;
    assert_eq!(same.headers[ETAG], "\"2\"");
    let activity = owner.get(&format!("{url}/activity")).await.body;
    assert_eq!(activity["items"][1]["changedFields"], json!(["assignees"]));
    assert_eq!(activity["items"][1]["actorUserId"], account(&root));

    // Every list of tasks shows them, and other edits keep them.
    let listed = viewer.get(&format!("{project}/tasks")).await.body;
    assert_eq!(listed["items"][0], assigned.body["data"]);
    let views = owner.get(&format!("{project}/views")).await.body;
    let view = views["items"][0]["id"].as_str().expect("view");
    let listed = viewer
        .get(&format!("{project}/views/{view}/tasks"))
        .await
        .body;
    assert_eq!(listed["items"][0]["assignees"], people(&everyone));
    let renamed = editor
        .write("PATCH", &url, Some("\"2\""), json!({"title":"Ship"}))
        .await;
    assert_eq!(renamed.body["data"]["assignees"], people(&everyone));

    let step = editor
        .write(
            "POST",
            &format!("{url}/subtasks"),
            Some("\"3\""),
            json!({"title":"Pack"}),
        )
        .await;
    let step = format!("{url}/subtasks/{}/assignees", data(&step.body, "id"));
    let assigned = editor
        .write("PUT", &step, Some(FIRST), body(&[&other]))
        .await;
    assert_eq!(assigned.body["data"]["assignees"], people(&[&other]));

    // Home finds the task through its own assignees and through its open subtasks.
    let mine = "/api/v1/planning/open-tasks?assignedToMe=true";
    assert_eq!(viewer.get(mine).await.body["total"], 1);
    let revision = editor.get(&url).await.headers[ETAG].clone();
    let revision = revision.to_str().expect("task ETag");
    let assigned = editor
        .write("PUT", &assignees, Some(revision), body(&[&user, &root]))
        .await;
    assert_eq!(assigned.status, StatusCode::OK, "{}", assigned.body);
    assert_eq!(viewer.get(mine).await.body["total"], 1);
    let subtask = step.trim_end_matches("/assignees");
    let revision = editor.get(subtask).await.headers[ETAG].clone();
    let revision = revision.to_str().expect("subtask ETag");
    let done = json!({"status":"done"});
    let done = editor.write("PATCH", subtask, Some(revision), done).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.body);
    assert_eq!(viewer.get(mine).await.body["total"], 0);
    assert_eq!(owner.get(mine).await.body["total"], 1);

    // Someone removed is no longer assigned, also after a new invitation.
    let member = format!("{project}/members/{}", account(&other));
    owner.write("DELETE", &member, None, Value::Null).await;
    let left = owner.get(&url).await.body;
    assert_eq!(left["data"]["assignees"], people(&[&user, &root]));
    join(&owner, &viewer, &project, "reviewer", "viewer").await;
    let left = owner.get(&url).await.body;
    assert_eq!(left["data"]["assignees"], people(&[&user, &root]));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn views_filter_by_assignee(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, member) = (client(&user), client(&root));
    let (_, project, shared) = task(&owner, "Launch").await;
    join(&owner, &member, &project, "root", "viewer").await;
    let tasks = format!("{project}/tasks");
    let mut ids = vec![shared];
    for title in ["Own", "Nobody"] {
        let parent = owner.get(&project).await;
        let parent = parent.headers[ETAG].to_str().expect("project ETag");
        let body = json!({"title":title});
        let created = owner.write("POST", &tasks, Some(parent), body).await;
        ids.push(data(&created.body, "id").to_owned());
    }
    let both = json!([account(&user), account(&root)]);
    for (id, people) in ids.iter().zip([both, json!([account(&user)])]) {
        let path = format!("{tasks}/{id}/assignees");
        let body = json!({"accountIds":people});
        let assigned = owner.write("PUT", &path, Some(FIRST), body).await;
        assert_eq!(assigned.status, StatusCode::OK, "{}", assigned.body);
    }

    let views = owner.get(&format!("{project}/views")).await;
    let view = &views.body["items"][0];
    let view = format!("{project}/views/{}", view["id"].as_str().expect("view"));
    let found = |reply: Reply| {
        let items = reply.body["items"].as_array().expect("tasks").iter();
        items
            .map(|item| ids.iter().position(|id| item["id"] == id.as_str()))
            .map(|at| at.expect("known task"))
            .collect::<Vec<_>>()
    };
    let sources = [tasks.clone(), format!("{view}/tasks")];
    for (query, own, theirs) in [
        ("assignee:ROOT", vec![0], vec![0]),
        ("assignee:@me", vec![0, 1], vec![0]),
        ("-assignee:@me", vec![2], vec![1, 2]),
        ("no:assignee", vec![2], vec![2]),
        ("assignee:root no:assignee", vec![], vec![]),
        ("assignee:stranger", vec![], vec![]),
        ("has:assignee -assignee:root", vec![1], vec![1]),
    ] {
        let query = query.replace(' ', "%20").replace('@', "%40");
        for source in &sources {
            let path = format!("{source}?filter={query}");
            assert_eq!(found(owner.get(&path).await), own, "{path}");
            assert_eq!(found(member.get(&path).await), theirs, "{path}");
        }
    }

    // A saved filter finds the tasks of whoever opens the view.
    let patch = json!({"filter":"assignee:@me","tableGrouping":"assignee"});
    let saved = owner.write("PATCH", &view, Some(FIRST), patch).await;
    assert_eq!(saved.body["data"]["tableGrouping"], "assignee");
    let path = format!("{view}/tasks");
    assert_eq!(found(owner.get(&path).await), [0, 1]);
    assert_eq!(found(member.get(&path).await), [0]);
}
