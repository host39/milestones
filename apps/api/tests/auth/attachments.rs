use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE, ETAG,
    LOCATION, X_CONTENT_TYPE_OPTIONS,
};
use futures_util::stream;
use http_body_util::BodyExt;
use milestones_api::LocalAttachments;
use milestones_database::{DbPool, operations::migrate};
use serde_json::{Value, json};
use tokio::fs;
use tower::ServiceExt;
use uuid::Uuid;

use crate::resources::{Client, FIRST, failure, guarded, sessions_with_storage};
use crate::tasks::{create_item, project};
use crate::{Reply, data, request, send};

const TASK: &str = "/api/v1/projects/{projectId}/tasks/{taskId}";
const ID: &str = "018d0000-0000-7000-8000-000000000001";
const SECOND: &str = "\"2\"";
const LIMIT: usize = 75_000;

pub async fn anonymous(router: &Router, openapi: &Value) {
    for suffix in ["", "/subtasks/{subtaskId}"] {
        let collection = format!("{TASK}{suffix}/attachments");
        let item = format!("{collection}/{{attachmentId}}");
        let path = collection
            .replace("{taskId}", ID)
            .replace("{projectId}", ID)
            .replace("{subtaskId}", ID);
        guarded(router, openapi, &path, &format!("{path}/{ID}"), &item).await;
        let post = &openapi["paths"][&collection]["post"];
        assert!(post["requestBody"]["content"]["multipart/form-data"].is_object());
        assert!(post["responses"]["201"]["headers"]["Location"].is_object());
        assert!(post["responses"]["413"].is_object());
        assert!(openapi["paths"][&item]["get"]["responses"]["200"]["content"]["application/octet-stream"].is_object());
    }
    let schemas = &openapi["components"]["schemas"];
    assert_eq!(
        schemas["UploadAttachment"]["properties"]["file"]["format"],
        "binary"
    );
    assert_eq!(
        schemas["PatchAttachmentRequest"]["additionalProperties"],
        false
    );
}

pub async fn disabled(router: &Router, token: &str) {
    let client = Client { router, token };
    let path = format!("/api/v1/projects/{ID}/tasks/{ID}/attachments");
    for reply in [
        client.get(&path).await,
        upload(&client, &path, "x", b"").await,
    ] {
        failure(
            &reply,
            StatusCode::SERVICE_UNAVAILABLE,
            "ATTACHMENTS_UNAVAILABLE",
        );
    }
}

fn part(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut data = format!("--boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\n").into_bytes();
    data.extend_from_slice(bytes);
    data.extend_from_slice(b"\r\n");
    data
}

async fn multipart(client: &Client<'_>, path: &str, mut data: Vec<u8>) -> Reply {
    data.extend_from_slice(b"--boundary--\r\n");
    // No Content-Length. Exercise streaming across HTTP frame boundaries.
    let frames = data
        .chunks(4096)
        .map(|chunk| Ok::<_, std::io::Error>(chunk.to_vec()))
        .collect::<Vec<_>>();
    let body = Body::from_stream(stream::iter(frames));
    let req = request("POST", path)
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .header(CONTENT_TYPE, "multipart/form-data; boundary=boundary")
        .body(body)
        .expect("request");
    send(client.router, req).await
}

pub async fn upload(client: &Client<'_>, path: &str, name: &str, bytes: &[u8]) -> Reply {
    multipart(client, path, part(name, bytes)).await
}

pub(crate) async fn downloaded(
    client: &Client<'_>,
    path: &str,
    bytes: &[u8],
    tag: &str,
    encoded: &str,
) {
    let req = request("GET", path)
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .body(Body::empty())
        .expect("request");
    let response = client.router.clone().oneshot(req).await.expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers[CONTENT_TYPE], "application/octet-stream");
    assert_eq!(
        headers[CONTENT_DISPOSITION],
        format!("attachment; filename=\"download\"; filename*=UTF-8''{encoded}")
    );
    assert_eq!(headers[CONTENT_LENGTH], bytes.len().to_string());
    assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(headers[ETAG], tag);
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .expect("stream")
            .to_bytes(),
        bytes
    );
}

async fn invalid(client: &Client<'_>, path: &str) {
    let oversized = upload(client, path, "image", &vec![1; LIMIT + 1]).await;
    failure(
        &oversized,
        StatusCode::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
    );
    let mut overhead = part("image", b"");
    overhead.extend_from_slice(b"--boundary--\r\n");
    overhead.resize(66_000, b' ');
    failure(
        &multipart(client, path, overhead).await,
        StatusCode::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
    );
    for data in [
        vec![],
        part("../x", b""),
        part("", b""),
        [part("a", b"x"), part("b", b"y")].concat(),
    ] {
        failure(
            &multipart(client, path, data).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    failure(
        &client.write("POST", path, None, json!({})).await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "UNSUPPORTED_MEDIA_TYPE",
    );
    assert_eq!(client.get(path).await.body, json!({"items":[],"total":0}));
}

async fn remove(client: &Client<'_>, path: &str, tag: &str) -> Reply {
    client.write("DELETE", path, Some(tag), Value::Null).await
}

async fn rename_file(owner: &Client<'_>, path: &str, rename: Value) {
    for input in [
        json!(["x"]),
        json!({"fileName":"../x"}),
        json!({"fileName":"x","byteSize":7}),
    ] {
        failure(
            &owner.write("PATCH", path, Some(FIRST), input).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    failure(
        &owner.write("PATCH", path, None, rename.clone()).await,
        StatusCode::PRECONDITION_REQUIRED,
        "PRECONDITION_REQUIRED",
    );
    failure(
        &owner
            .write(
                "PATCH",
                path,
                Some(FIRST),
                json!({"fileName":"x".repeat(65536)}),
            )
            .await,
        StatusCode::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
    );
    let changed = owner
        .write("PATCH", path, Some(FIRST), rename.clone())
        .await;
    assert_eq!(changed.headers[ETAG], SECOND);
    assert_eq!(changed.body["data"]["byteSize"], LIMIT);
    assert_eq!(changed.body["data"]["mediaType"], "image/png");
    for reply in [
        owner.write("PATCH", path, Some(FIRST), rename).await,
        remove(owner, path, FIRST).await,
    ] {
        failure(&reply, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
}

async fn created_path(owner: &Client<'_>, collection: &str, bytes: &[u8]) -> String {
    let created = upload(owner, collection, "café.png", bytes).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    assert_eq!(created.headers[ETAG], FIRST);
    assert_eq!(created.headers[CACHE_CONTROL], "private, no-store");
    let item_id = data(&created.body, "id");
    let path = format!("{collection}/{item_id}");
    assert_eq!(created.headers[LOCATION], path);
    let item = &created.body["data"];
    assert_eq!(item["fileName"], "café.png");
    assert_eq!(item["mediaType"], "image/png");
    assert_eq!(item["byteSize"], LIMIT);
    assert!(item.get("ownerId").is_none());
    assert_eq!(
        owner.get(collection).await.body,
        json!({"items":[item],"total":1})
    );
    assert_eq!(
        owner
            .get(&format!("{collection}?offset=1&limit=1"))
            .await
            .body,
        json!({"items":[],"total":1})
    );
    path
}

async fn lifecycle(owner: &Client<'_>, other: &Client<'_>, collection: &str, sibling: &str) {
    let bytes = vec![0xff; LIMIT];
    let path = created_path(owner, collection, &bytes).await;
    let (_, item_id) = path.rsplit_once('/').expect("attachment ID");
    downloaded(owner, &path, &bytes, FIRST, "caf%C3%A9%2Epng").await;
    let rename = json!({"fileName":"new name"});
    for reply in [
        other.get(collection).await,
        other.get(&path).await,
        upload(other, collection, "x", b"").await,
        other
            .write("PATCH", &path, Some(FIRST), rename.clone())
            .await,
        remove(other, &path, FIRST).await,
        owner.get(&format!("{sibling}/{item_id}")).await,
        remove(owner, &format!("{sibling}/{item_id}"), FIRST).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
    rename_file(owner, &path, rename).await;
    downloaded(owner, &path, &bytes, SECOND, "new%20name").await;
    assert_eq!(
        remove(owner, &path, SECOND).await.status,
        StatusCode::NO_CONTENT
    );
    failure(
        &owner.get(&path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}

async fn interrupted_promotion(
    storage: &LocalAttachments,
    root: &std::path::Path,
    owner: &str,
    id: &str,
) {
    let published = root.join(format!("{owner}.{id}"));
    let pending = root.join(format!("{owner}.{id}.pending"));
    fs::rename(&published, &pending)
        .await
        .expect("pending only");
    fs::write(&published, b"unrelated")
        .await
        .expect("unexpected destination");
    storage.reconcile().await.expect("retry without clobbering");
    assert_eq!(fs::read(&published).await.expect("unchanged"), b"unrelated");
    assert_eq!(fs::read(&pending).await.expect("retained"), b"child");
    fs::remove_file(&published).await.expect("remove collision");
    storage.reconcile().await.expect("finish promotion");
    assert_eq!(fs::read(&published).await.expect("promoted"), b"child");
    fs::hard_link(&published, &pending)
        .await
        .expect("both names after a crash");
    storage
        .reconcile()
        .await
        .expect("finish interrupted unlink");
    assert!(!fs::try_exists(pending).await.expect("pending link"));
    assert_eq!(fs::read(&published).await.expect("preserved"), b"child");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn stores_scoped_files_and_reconciles_deletions(pool: DbPool) {
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    migrate::run(&pool).await.expect("migrated");
    let storage = Arc::new(
        LocalAttachments::open(&root, pool.clone())
            .await
            .expect("storage"),
    );
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), LIMIT as u64))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let garden = project(&owner).await;
    let (task, _) = create_item(
        &owner,
        &format!("{garden}/tasks"),
        FIRST,
        json!({"title":"Plant"}),
    )
    .await;
    let (leaf, _) = create_item(
        &owner,
        &format!("{task}/subtasks"),
        FIRST,
        json!({"title":"Sow"}),
    )
    .await;
    let parent = format!("{task}/attachments");
    let child = format!("{leaf}/attachments");
    invalid(&owner, &parent).await;
    lifecycle(&owner, &other, &parent, &child).await;
    lifecycle(&owner, &other, &child, &parent).await;
    assert_eq!(std::fs::read_dir(&root).expect("root").count(), 2);
    let first = upload(&owner, &parent, "empty.png", b"").await;
    let second = upload(&owner, &child, "child.png", b"child").await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    let task_file = format!("{parent}/{}", data(&first.body, "id"));
    let leaf_file = format!("{child}/{}", data(&second.body, "id"));
    interrupted_promotion(
        &storage,
        &root,
        user["data"]["user"]["id"].as_str().expect("owner"),
        data(&second.body, "id"),
    )
    .await;
    storage.reconcile().await.expect("reconcile live files");
    downloaded(&owner, &task_file, b"", FIRST, "empty%2Epng").await;
    downloaded(&owner, &leaf_file, b"child", FIRST, "child%2Epng").await;
    assert_eq!(
        remove(&owner, &task, SECOND).await.status,
        StatusCode::NO_CONTENT
    );
    failure(
        &owner.get(&leaf_file).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    drop(router);
    drop(storage);

    let orphan = Uuid::now_v7();
    let path = root.join(format!(
        "{}.{orphan}.pending",
        user["data"]["user"]["id"].as_str().expect("owner")
    ));
    fs::write(&path, b"pending")
        .await
        .expect("simulate interrupted upload");
    let mut tx = pool.begin().await.expect("transaction");
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"matt"))
        .bind(orphan)
        .execute(&mut *tx)
        .await
        .expect("unresolved publisher");
    let storage = LocalAttachments::open(&root, pool.clone())
        .await
        .expect("restart");
    storage.reconcile().await.expect("collect descendants");
    assert_eq!(fs::read(&path).await.expect("unresolved file"), b"pending");
    tx.rollback().await.expect("abort publication");
    storage.reconcile().await.expect("retry");
    drop(storage);
    fs::remove_file(root.join(".milestones-root"))
        .await
        .expect("root marker");
    fs::remove_file(root.join(".milestones"))
        .await
        .expect("marker");
    fs::remove_dir(root)
        .await
        .expect("all orphaned and deleted files removed");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn refuses_a_different_database_and_retains_unknown_published_files(pool: DbPool) {
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    migrate::run(&pool).await.expect("first baseline");
    let storage = LocalAttachments::open(&root, pool.clone())
        .await
        .expect("bind first installation");
    let path = root.join(format!("{}.{}", Uuid::new_v4(), Uuid::now_v7()));
    fs::write(&path, b"published")
        .await
        .expect("published file");
    storage
        .reconcile()
        .await
        .expect("old backup may lack a row");
    // SQLx supplied a private database. Recreate its baseline to get a different identity.
    migrate::MIGRATOR
        .undo(&pool, 0)
        .await
        .expect("undo test baseline");
    migrate::run(&pool).await.expect("second baseline");
    assert!(storage.reconcile().await.is_err());
    drop(storage);
    assert!(LocalAttachments::open(&root, pool).await.is_err());
    assert_eq!(fs::read(&path).await.expect("first file"), b"published");
    fs::remove_file(path).await.expect("test file");
    fs::remove_file(root.join(".milestones-root"))
        .await
        .expect("root marker");
    fs::remove_file(root.join(".milestones"))
        .await
        .expect("marker");
    fs::remove_dir(root).await.expect("test directory");
}
