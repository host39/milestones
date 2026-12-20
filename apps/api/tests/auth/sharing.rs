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
