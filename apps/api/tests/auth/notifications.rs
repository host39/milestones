use axum::http::StatusCode;
use axum::http::header::ETAG;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::comments::task;
use crate::resources::{Client, failure, sessions};
use crate::sharing::{account, join};
use crate::{Reply, data, read, register, unauthorized};

const INBOX: &str = "/api/v1/notifications";
const UNREAD: &str = "/api/v1/notifications?unread=true";
const SETTINGS: &str = "/api/v1/notification-settings";

#[track_caller]
fn done(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
}

/// The kinds in an account's inbox, newest first.
async fn kinds(client: &Client<'_>) -> Vec<String> {
    let inbox = client.get(INBOX).await;
    assert_eq!(inbox.status, StatusCode::OK, "{}", inbox.body);
    let items = inbox.body["items"].as_array().expect("notifications");
    assert_eq!(inbox.body["total"], items.len());
    items
        .iter()
        .map(|item| item["kind"].as_str().expect("kind").to_owned())
        .collect()
}

async fn edit(client: &Client<'_>, method: &str, path: &str, url: &str, body: Value) {
    let tag = client.get(url).await.headers[ETAG].clone();
    let reply = client
        .write(method, path, Some(tag.to_str().expect("ETag")), body)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

async fn comment(client: &Client<'_>, url: &str, body: &str) {
    let reply = client
        .write(
            "POST",
            &format!("{url}/comments"),
            None,
            json!({"body":body}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn people_hear_of_assignments_mentions_and_comments(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "reviewer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, outsider) = (client(&user), client(&root), client(&other));
    for path in [INBOX, SETTINGS] {
        unauthorized(&read(&router, path, None).await);
    }
    let (_, project, task_id) = task(&owner, "Launch").await;
    let url = format!("{project}/tasks/{task_id}");
    join(&owner, &editor, &project, "root", "editor").await;

    // An assignment is told once, and never to the person who made it.
    let both = json!({"accountIds":[account(&user), account(&root)]});
    let assignees = format!("{url}/assignees");
    edit(&owner, "PUT", &assignees, &url, both.clone()).await;
    edit(&owner, "PUT", &assignees, &url, both).await;
    let inbox = editor.get(INBOX).await.body;
    let item = &inbox["items"][0];
    assert_eq!(inbox["total"], 1);
    assert_eq!(item["kind"], "assigned");
    assert_eq!(item["taskId"], task_id);
    assert_eq!(item["read"], false);
    assert_eq!(item["actor"], user["data"]["user"]["displayName"]);
    assert_eq!(item["actorUsername"], user["data"]["user"]["username"]);
    if crate::device::is_selected() {
        assert_eq!(item["savedName"], user["data"]["user"]["username"]);
    } else {
        assert!(item.get("savedName").is_none());
    }
    assert_eq!(item["id"].as_str().expect("ID").as_bytes()[14], b'7');
    assert!(kinds(&owner).await.is_empty());

    // A comment that mentions an assignee is told as the mention only.
    comment(&owner, &url, "Ready?").await;
    comment(&owner, &url, "@Root please look, and @reviewer too").await;
    comment(&editor, &url, "Looks good").await;
    assert_eq!(kinds(&editor).await, ["mentioned", "commented", "assigned"]);
    assert_eq!(kinds(&owner).await, ["commented"]);
    assert!(kinds(&outsider).await.is_empty());

    // Only names that are new to a description are told.
    for description in ["Ask @root", "Ask @root today", "No names"] {
        edit(
            &owner,
            "PATCH",
            &url,
            &url,
            json!({"description":description}),
        )
        .await;
    }
    assert_eq!(kinds(&editor).await.len(), 4);

    // Reading is personal.
    let first = inbox["items"][0]["id"].as_str().expect("notification ID");
    let mark = |read| json!({"read":read});
    let path = format!("{INBOX}/{first}");
    done(&editor.write("PATCH", &path, None, mark(true)).await);
    assert_eq!(editor.get(UNREAD).await.body["total"], 3);
    done(&editor.write("PATCH", &path, None, mark(false)).await);
    assert_eq!(editor.get(UNREAD).await.body["total"], 4);
    failure(
        &owner.write("PATCH", &path, None, mark(true)).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let read_all = format!("{INBOX}/read");
    done(&editor.write("POST", &read_all, None, Value::Null).await);
    assert_eq!(editor.get(UNREAD).await.body["total"], 0);
    assert_eq!(owner.get(UNREAD).await.body["total"], 1);

    // Turned off, then muted. A muted project the account cannot open is dropped.
    let settings = |mentioned, muted: &[&str]| json!({"assigned":true,"mentioned":mentioned,"commented":true,"mutedProjects":muted});
    let everything = settings(true, &[]);
    assert_eq!(editor.get(SETTINGS).await.body["data"], everything);
    let save = |body| editor.write("PUT", SETTINGS, None, body);
    done(&save(settings(false, &[])).await);
    comment(&owner, &url, "@root again").await;
    assert_eq!(kinds(&editor).await[0], "commented");
    let muted = project.rsplit('/').next().expect("project ID");
    done(&save(settings(true, &[muted, &task_id])).await);
    assert_eq!(
        editor.get(SETTINGS).await.body["data"],
        settings(true, &[muted])
    );
    comment(&owner, &url, "@root once more").await;
    assert_eq!(kinds(&editor).await.len(), 5);

    // Without access nothing is left to see.
    let member = format!("{project}/members/{}", account(&root));
    done(&owner.write("DELETE", &member, None, Value::Null).await);
    assert!(kinds(&editor).await.is_empty());
}
