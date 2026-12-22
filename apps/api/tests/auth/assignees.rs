use axum::http::StatusCode;
use axum::http::header::ETAG;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::comments::task;
use crate::resources::{Client, FIRST, failure, sessions};
use crate::sharing::{account, join};
use crate::{data, register};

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

    // Someone removed is no longer assigned, also after a new invitation.
    let member = format!("{project}/members/{}", account(&other));
    owner.write("DELETE", &member, None, Value::Null).await;
    let left = owner.get(&url).await.body;
    assert_eq!(left["data"]["assignees"], people(&[&user, &root]));
    join(&owner, &viewer, &project, "reviewer", "viewer").await;
    let left = owner.get(&url).await.body;
    assert_eq!(left["data"]["assignees"], people(&[&user, &root]));
}
