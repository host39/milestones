use axum::http::StatusCode;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::comments::task;
use crate::resources::{Client, failure, sessions};
use crate::{data, register};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_assigns_active_task_members_and_revocation_clears_the_assignment(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "reviewer", None).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let writer = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let reader = Client {
        router: &router,
        token: data(&other, "token"),
    };
    let member = other["data"]["user"]["id"].as_str().expect("member ID");
    let writer_id = root["data"]["user"]["id"].as_str().expect("writer ID");
    let name = &other["data"]["user"]["displayName"];
    let (project_id, project_url, task_id) = task(&owner, "Launch").await;
    let (_, other_project_url, other_task) = task(&owner, "Internal").await;
    let assignment = format!("{project_url}/tasks/{task_id}/assignee");
    let misplaced = format!("{project_url}/tasks/{other_task}/assignee");
    let grant = format!("{project_url}/readers/{member}");
    let other_grant = format!("{other_project_url}/readers/{member}/tasks");
    let shared = format!("/api/v1/shared-projects/{project_id}/tasks");
    let shared_names = format!("{shared}?includeAssignees=true");
    let body = json!({ "assigneeId": member });
    let missing = StatusCode::NOT_FOUND;
    let no_content = StatusCode::NO_CONTENT;

    assert_eq!(
        owner
            .write("PUT", &other_grant, None, Value::Null)
            .await
            .status,
        no_content
    );
    assert_eq!(
        owner.write("PUT", &grant, None, Value::Null).await.status,
        no_content
    );
    assert_eq!(
        owner.get(&assignment).await.body["data"]["candidates"],
        json!({ "items": [], "total": 0 })
    );
    failure(
        &owner.write("PUT", &assignment, None, body.clone()).await,
        missing,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &reader.get(&shared_names).await,
        missing,
        "ENTITY_NOT_FOUND",
    );

    assert_eq!(
        owner
            .write("PUT", &format!("{grant}/tasks"), None, Value::Null)
            .await
            .status,
        no_content
    );
    let writer_grant = format!("{project_url}/readers/{writer_id}/write");
    assert_eq!(
        owner
            .write("PUT", &writer_grant, None, Value::Null)
            .await
            .status,
        no_content
    );

    failure(
        &writer.write("PUT", &assignment, None, body.clone()).await,
        missing,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &writer.write("DELETE", &assignment, None, Value::Null).await,
        missing,
        "ENTITY_NOT_FOUND",
    );
    failure(&reader.get(&assignment).await, missing, "ENTITY_NOT_FOUND");
    failure(
        &owner.write("PUT", &misplaced, None, body.clone()).await,
        missing,
        "ENTITY_NOT_FOUND",
    );

    let baseline = reader.get(&shared).await.body;
    assert_eq!(
        owner
            .write("PUT", &assignment, None, body.clone())
            .await
            .status,
        no_content
    );
    let assigned = owner.get(&assignment).await;
    assert_eq!(assigned.status, StatusCode::OK);
    let expected = json!({ "id": member, "displayName": name });
    assert_eq!(assigned.body["data"]["assignee"], expected);
    assert!(
        assigned.body["data"]["candidates"]["items"]
            .as_array()
            .expect("eligible members")
            .contains(&expected)
    );
    assert_eq!(reader.get(&shared).await.body, baseline);
    let visible = writer.get(&shared_names).await;
    assert_eq!(visible.status, StatusCode::OK);
    assert_eq!(&visible.body["items"][0]["assigneeName"], name);
    assert!(visible.body["items"][0].get("assigneeId").is_none());

    assert_eq!(
        owner
            .write("DELETE", &assignment, None, Value::Null)
            .await
            .status,
        no_content
    );
    assert_eq!(writer.get(&shared_names).await.body, baseline);
    assert_eq!(
        owner
            .write("PUT", &assignment, None, body.clone())
            .await
            .status,
        no_content
    );
    assert_eq!(
        owner
            .write("DELETE", &grant, None, Value::Null)
            .await
            .status,
        no_content
    );
    assert!(owner.get(&assignment).await.body["data"]["assignee"].is_null());
    assert_eq!(writer.get(&shared_names).await.body, baseline);
    failure(
        &reader.get(&shared_names).await,
        missing,
        "ENTITY_NOT_FOUND",
    );
    failure(
        &owner.write("PUT", &assignment, None, body).await,
        missing,
        "ENTITY_NOT_FOUND",
    );
}
