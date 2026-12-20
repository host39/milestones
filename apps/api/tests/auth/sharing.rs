use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::projects::COLLECTION;
use crate::resources::{Client, FIRST, failure, hidden, sessions};
use crate::{data, read, register, unauthorized};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn project_summary_access_is_scoped_to_an_active_grant(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    let other = register(&router, "observer", None).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let reader = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let outsider = Client {
        router: &router,
        token: data(&other, "token"),
    };
    let reader_id = root["data"]["user"]["id"].as_str().expect("reader ID");
    let other_id = other["data"]["user"]["id"].as_str().expect("outsider ID");
    let created = owner
        .write(
            "POST",
            COLLECTION,
            None,
            json!({"title":"Launch","description":"Public update","readme":"Private notes"}),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let project = created.headers[LOCATION].to_str().expect("project URL");
    let id = data(&created.body, "id");
    let grant = format!("{project}/readers/{reader_id}");
    let other_grant = format!("{project}/readers/{other_id}");
    let shared = format!("/api/v1/shared-projects/{id}");
    let shared_list = "/api/v1/shared-projects";

    let signed_out = read(&router, &shared, None).await;
    unauthorized(&signed_out);
    assert_eq!(signed_out.headers[CACHE_CONTROL], "private, no-store");
    unauthorized(&read(&router, shared_list, None).await);
    assert_eq!(
        reader.get(shared_list).await.body,
        json!({"items":[],"total":0})
    );
    not_shared(&reader, &shared).await;
    failure(
        &outsider.write("PUT", &grant, None, Value::Null).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    for _ in 0..2 {
        assert_eq!(
            owner.write("PUT", &grant, None, Value::Null).await.status,
            StatusCode::NO_CONTENT,
        );
    }
    let summary = reader.get(&shared).await;
    assert_eq!(summary.status, StatusCode::OK);
    assert_eq!(summary.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        summary.body["data"],
        json!({"id":id,"title":"Launch","description":"Public update","status":"open","start":null,"end":null}),
    );
    let listed = reader.get(shared_list).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        listed.body,
        json!({"items":[summary.body["data"]],"total":1})
    );
    let next = reader.get(&format!("{shared_list}?limit=1&offset=1")).await;
    assert_eq!(next.body, json!({"items":[],"total":1}));
    assert_eq!(
        outsider.get(shared_list).await.body,
        json!({"items":[],"total":0})
    );
    not_shared(&outsider, &shared).await;
    hidden(&reader, project).await;

    check_inactive_recipient(&pool, &owner, &reader, other_id, &other_grant).await;
    let archived = owner
        .write("PATCH", project, Some(FIRST), json!({"archived":true}))
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    not_shared(&reader, &shared).await;
    assert_eq!(
        reader.get(shared_list).await.body,
        json!({"items":[],"total":0})
    );
    for _ in 0..2 {
        assert_eq!(
            owner
                .write("DELETE", &grant, None, Value::Null)
                .await
                .status,
            StatusCode::NO_CONTENT,
        );
    }
    let restored = owner
        .write(
            "PATCH",
            project,
            archived.headers[ETAG].to_str().ok(),
            json!({"archived":false}),
        )
        .await;
    assert_eq!(restored.status, StatusCode::OK);
    not_shared(&reader, &shared).await;
    assert_eq!(
        reader.get(shared_list).await.body,
        json!({"items":[],"total":0})
    );
    assert_eq!(
        owner.write("PUT", &grant, None, Value::Null).await.status,
        StatusCode::NO_CONTENT,
    );
    assert_eq!(
        owner
            .write(
                "DELETE",
                project,
                restored.headers[ETAG].to_str().ok(),
                Value::Null
            )
            .await
            .status,
        StatusCode::NO_CONTENT,
    );
    not_shared(&reader, &shared).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn project_task_sharing_requires_explicit_owner_grant_and_stops_after_revocation(
    pool: DbPool,
) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "observer", None).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let reader = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let outsider = Client {
        router: &router,
        token: data(&other, "token"),
    };
    let reader_id = root["data"]["user"]["id"].as_str().expect("reader ID");
    let project = owner
        .write("POST", COLLECTION, None, json!({"title":"Launch"}))
        .await;
    assert_eq!(project.status, StatusCode::CREATED);
    let project_url = project.headers[LOCATION].to_str().expect("project URL");
    let tasks = format!("{project_url}/tasks");
    let item = owner
        .write(
            "POST",
            &tasks,
            Some(FIRST),
            json!({
                "title":"Handoff",
                "description":"Private task notes",
                "priority":"high",
                "start":"2026-03-25",
                "end":"2026-03-30"
            }),
        )
        .await;
    assert_eq!(item.status, StatusCode::CREATED);
    let task_url = item.headers[LOCATION].to_str().expect("task URL");
    let leaf = owner
        .write(
            "POST",
            &format!("{task_url}/subtasks"),
            Some(FIRST),
            json!({"title":"Private child"}),
        )
        .await;
    assert_eq!(leaf.status, StatusCode::CREATED);
    let project_tag = owner.get(project_url).await;
    let deleted = owner
        .write(
            "POST",
            &tasks,
            project_tag.headers[ETAG].to_str().ok(),
            json!({"title":"Deleted task"}),
        )
        .await;
    assert_eq!(deleted.status, StatusCode::CREATED);
    assert_eq!(
        owner
            .write(
                "DELETE",
                deleted.headers[LOCATION].to_str().expect("task URL"),
                deleted.headers[ETAG].to_str().ok(),
                Value::Null
            )
            .await
            .status,
        StatusCode::NO_CONTENT
    );

    let shared = format!("/api/v1/shared-projects/{}", data(&project.body, "id"));
    let task_page = format!("{shared}/tasks");
    let readers = format!("{project_url}/readers");
    let summary_grant = format!("{readers}/{reader_id}");
    let task_grant = format!("{summary_grant}/tasks");
    unauthorized(&read(&router, &task_page, None).await);
    unauthorized(&read(&router, &readers, None).await);
    not_shared(&reader, &task_page).await;
    not_shared(&reader, &readers).await;
    failure(
        &outsider.write("PUT", &task_grant, None, Value::Null).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    assert_eq!(
        owner
            .write("PUT", &summary_grant, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(reader.get(&shared).await.status, StatusCode::OK);
    not_shared(&reader, &task_page).await;
    let grants = owner.get(&readers).await;
    assert_eq!(grants.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        grants.body,
        json!({"items":[{"id":reader_id,"readTasks":false}],"total":1})
    );

    for grant in [&task_grant, &task_grant, &summary_grant] {
        assert_eq!(
            owner.write("PUT", grant, None, Value::Null).await.status,
            StatusCode::NO_CONTENT
        );
    }
    let shared_tasks = reader.get(&task_page).await;
    assert_eq!(shared_tasks.status, StatusCode::OK);
    assert_eq!(shared_tasks.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        shared_tasks.body,
        json!({
            "items":[{
                "id":data(&item.body, "id"), "title":"Handoff", "status":"todo", "priority":"high",
                "start":"2026-03-25", "end":"2026-03-30"
            }],
            "total":1
        })
    );
    assert_eq!(
        reader
            .get(&format!("{task_page}?limit=1&offset=1"))
            .await
            .body,
        json!({"items":[],"total":1})
    );
    assert_eq!(
        owner.get(&readers).await.body,
        json!({"items":[{"id":reader_id,"readTasks":true}],"total":1})
    );
    not_shared(&outsider, &task_page).await;
    not_shared(&reader, &readers).await;
    hidden(&reader, task_url).await;

    let current = owner.get(project_url).await;
    let archived = owner
        .write(
            "PATCH",
            project_url,
            current.headers[ETAG].to_str().ok(),
            json!({"archived":true}),
        )
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    not_shared(&reader, &task_page).await;
    assert_eq!(
        owner
            .write("DELETE", &summary_grant, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    let restored = owner
        .write(
            "PATCH",
            project_url,
            archived.headers[ETAG].to_str().ok(),
            json!({"archived":false}),
        )
        .await;
    assert_eq!(restored.status, StatusCode::OK);
    not_shared(&reader, &shared).await;
    not_shared(&reader, &task_page).await;
    assert_eq!(
        owner.get(&readers).await.body,
        json!({"items":[],"total":0})
    );
}

async fn check_inactive_recipient(
    pool: &DbPool,
    owner: &Client<'_>,
    admin: &Client<'_>,
    account: &str,
    grant: &str,
) {
    // The test account is already registered. Mark it pending to exercise an
    // identity-provider enrolment before approval without an external issuer.
    sqlx::query("UPDATE auth.users SET pending_since = now() WHERE id = $1::text::uuid")
        .bind(account)
        .execute(pool)
        .await
        .expect("pending account fixture");
    failure(
        &owner.write("PUT", grant, None, Value::Null).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let account_path = format!("/api/admin/users/{account}");
    assert_eq!(
        admin
            .write("POST", &format!("{account_path}/approve"), None, json!({}))
            .await
            .status,
        StatusCode::OK,
    );
    assert_eq!(
        admin
            .write("PATCH", &account_path, None, json!({"disabled":true}))
            .await
            .status,
        StatusCode::OK,
    );
    failure(
        &owner.write("PUT", grant, None, Value::Null).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}

async fn not_shared(client: &Client<'_>, path: &str) {
    failure(
        &client.get(path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}
