use axum::Router;
use axum::http::StatusCode;
use milestones_core::BoxError;
use milestones_database::DbPool;
use rsauth::ports::{RandomTokens, TokenIssuer};
use serde_json::{Value, json};

use crate::encrypted::{line, start};
use crate::mcp::{app_with_storage, call, connection, settings, tokens};
use crate::resources::Client;
use crate::sealed::storage;
use crate::sharing::join;
use crate::{config, data, register};

async fn refused(app: &Router, token: &str, change: &Value, blocker: &str) {
    let error = call(
        app,
        token,
        "undo_change",
        json!({"changeId":change["changeId"]}),
    )
    .await
    .unwrap_err();
    assert!(error.contains(blocker), "expected {blocker}: {error}");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn creation_undo_names_new_content_and_allows_an_empty_subtask(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (folder, files) = storage(&pool).await;
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool, &auth, Some((files, 1024)), config());
    let root = register(&app, "root", Some(setup.expose())).await;
    let other = register(&app, "collaborator", None).await;
    let owner = Client {
        router: &app,
        token: data(&root, "token"),
    };
    let member = Client {
        router: &app,
        token: data(&other, "token"),
    };
    assert_eq!(
        settings(
            &owner,
            json!({
                "enabled": true, "allowDestructive": false, "projectIds": null
            })
        )
        .await
        .status,
        StatusCode::OK
    );
    let (token, _) = connection(&owner, "Creation undo", true, false, None).await;
    let new_goal = |title| call(&app, &token, "create_goal", json!({"title":title}));
    let new_project = |title| call(&app, &token, "create_project", json!({"title":title}));
    let new_task = |project: Value| {
        call(
            &app,
            &token,
            "create_task",
            json!({"projectId":project,"title":"Created task"}),
        )
    };

    let goal = new_goal("Project in goal").await.unwrap();
    let child = call(
        &app,
        &token,
        "create_project",
        json!({"goalId":goal["id"],"title":"Linked project"}),
    )
    .await
    .unwrap();
    refused(&app, &token, &goal, "linked projects").await;
    assert_eq!(
        owner
            .get(&format!(
                "/api/v1/projects/{}",
                child["id"].as_str().unwrap()
            ))
            .await
            .body["data"]["goalId"],
        goal["id"]
    );

    let goal = new_goal("Goal with a file").await.unwrap();
    let file = format!("/api/v1/goals/{}/attachments", goal["id"].as_str().unwrap());
    let wire = line(&app, &root, false);
    let (device, _) = start(&wire, &root).await;
    assert_eq!(
        device
            .upload(&file, "notes.txt", "text/plain", b"Goal notes")
            .await
            .status,
        StatusCode::CREATED
    );
    refused(&app, &token, &goal, "files").await;
    assert_eq!(owner.get(&file).await.body["total"], 1);

    for (record, collection) in [
        (new_goal("Goal progress").await.unwrap(), "goals"),
        (new_project("Project progress").await.unwrap(), "projects"),
    ] {
        let updates = format!(
            "/api/v1/{collection}/{}/status-updates",
            record["id"].as_str().unwrap()
        );
        let added = owner
            .write(
                "POST",
                &updates,
                None,
                json!({"state":"onTrack","note":"Keep this"}),
            )
            .await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
        refused(&app, &token, &record, "status updates").await;
        assert_eq!(
            owner.get(&updates).await.body["items"][0]["note"],
            "Keep this"
        );
    }

    let invitation = new_project("Pending collaborator").await.unwrap();
    let path = format!("/api/v1/projects/{}", invitation["id"].as_str().unwrap());
    let invited = owner
        .write(
            "POST",
            &format!("{path}/members"),
            None,
            json!({"account":"collaborator","role":"viewer"}),
        )
        .await;
    assert_eq!(invited.status, StatusCode::NO_CONTENT, "{}", invited.body);
    refused(&app, &token, &invitation, "invitations").await;
    let pending = member.get("/api/v1/invitations").await;
    let invite_id = pending.body["items"][0]["id"].as_str().unwrap();
    assert_eq!(
        member
            .write(
                "POST",
                &format!("/api/v1/invitations/{invite_id}/accept"),
                None,
                Value::Null
            )
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    refused(&app, &token, &invitation, "members").await;
    assert_eq!(member.get(&path).await.status, StatusCode::OK);

    let project = new_project("Comments on task").await.unwrap();
    let path = format!("/api/v1/projects/{}", project["id"].as_str().unwrap());
    join(&owner, &member, &path, "collaborator", "editor").await;
    let task = new_task(project["id"].clone()).await.unwrap();
    let comments = format!("{path}/tasks/{}/comments", task["id"].as_str().unwrap());
    assert_eq!(
        member
            .write("POST", &comments, None, json!({"body":"Keep my comment"}))
            .await
            .status,
        StatusCode::CREATED
    );
    refused(&app, &token, &task, "comments").await;

    let subtask = call(
        &app,
        &token,
        "create_task",
        json!({"projectId":project["id"],"parentTaskId":task["id"],"title":"Empty subtask"}),
    )
    .await
    .unwrap();
    let undo = call(
        &app,
        &token,
        "undo_change",
        json!({"changeId":subtask["changeId"]}),
    )
    .await
    .unwrap();
    assert_eq!(undo["undone"], true);
    call(&app, &token, "get_task", json!({"taskId":subtask["id"]}))
        .await
        .unwrap_err();
    assert_eq!(
        owner.get(&comments).await.body["items"][0]["body"],
        "Keep my comment"
    );
    tokio::fs::remove_dir_all(folder).await?;
    Ok(())
}
