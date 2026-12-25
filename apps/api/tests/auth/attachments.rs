#[path = "attachments/quota.rs"]
mod quota;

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
    for parent in [
        "/api/v1/goals/{goalId}".to_owned(),
        TASK.to_owned(),
        format!("{TASK}/subtasks/{{subtaskId}}"),
    ] {
        let collection = format!("{parent}/attachments");
        let item = format!("{collection}/{{attachmentId}}");
        let path = collection
            .replace("{goalId}", ID)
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
    let preview = format!("{path}?thumbnail=true");
    assert_eq!(
        owner.get(&preview).await.status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    let rename = json!({"fileName":"new name"});
    for reply in [
        other.get(collection).await,
        other.get(&preview).await,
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
    migrate::prepare(&pool, true).await.expect("migrated");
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
    let goal_id = crate::projects::goal(&owner).await;
    let goal = format!("/api/v1/goals/{goal_id}");
    let goal_files = format!("{goal}/attachments");
    let parent = format!("{task}/attachments");
    let child = format!("{leaf}/attachments");
    invalid(&owner, &goal_files).await;
    lifecycle(&owner, &other, &goal_files, &parent).await;
    verify_chunks(&owner, &other, &goal_files, &parent).await;
    verify_preview(&owner, &parent).await;
    invalid(&owner, &parent).await;
    lifecycle(&owner, &other, &parent, &child).await;
    lifecycle(&owner, &other, &child, &parent).await;
    assert_eq!(std::fs::read_dir(&root).expect("root").count(), 2);
    let first = upload(&owner, &parent, "empty.png", b"").await;
    let second = upload(&owner, &child, "child.png", b"child").await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    assert_eq!(first.body["data"].get("goalId"), Some(&Value::Null));
    let plan = upload(&owner, &goal_files, "plan.png", b"goal").await;
    assert_eq!(plan.status, StatusCode::CREATED);
    assert_eq!(plan.body["data"]["goalId"], goal_id);
    for key in ["projectId", "taskId", "subtaskId"] {
        assert_eq!(plan.body["data"].get(key), Some(&Value::Null));
    }
    let goal_file = format!("{goal_files}/{}", data(&plan.body, "id"));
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
    downloaded(&owner, &goal_file, b"goal", FIRST, "plan%2Epng").await;
    assert_eq!(
        remove(&owner, &goal, FIRST).await.status,
        StatusCode::NO_CONTENT
    );
    for path in [&goal_files, &goal_file] {
        failure(
            &owner.get(path).await,
            StatusCode::NOT_FOUND,
            "ENTITY_NOT_FOUND",
        );
    }
    failure(
        &upload(&owner, &goal_files, "late", b"x").await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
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
    migrate::prepare(&pool, true).await.expect("first baseline");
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
    migrate::prepare(&pool, true)
        .await
        .expect("second baseline");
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

async fn verify_preview(owner: &Client<'_>, collection: &str) {
    let mut file = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(640, 320)
        .write_to(&mut file, image::ImageFormat::Png)
        .unwrap();
    let reply = upload(owner, collection, "picture.png", file.get_ref()).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let path = reply.headers[LOCATION].to_str().unwrap();
    let req = request("GET", &format!("{path}?thumbnail=true"))
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .body(Body::empty())
        .unwrap();
    let response = owner.router.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers[CONTENT_TYPE], "image/png");
    assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[CACHE_CONTROL], "private, no-store");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let image = image::load_from_memory(&bytes).unwrap();
    assert_eq!((image.width(), image.height()), (320, 160));
    assert_eq!(
        remove(owner, path, FIRST).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        owner.get(&format!("{path}?thumbnail=true")).await.status,
        StatusCode::NOT_FOUND
    );
}

async fn chunk(
    client: &Client<'_>,
    path: &str,
    id: Option<&str>,
    offset: u64,
    bytes: &[u8],
) -> Reply {
    let mut data = part("file", bytes);
    data.extend_from_slice(b"--boundary--\r\n");
    let mut req = request("POST", path)
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .header(CONTENT_TYPE, "multipart/form-data; boundary=boundary")
        .header("upload-length", "6")
        .header("upload-offset", offset);
    if let Some(id) = id {
        req = req.header("upload-id", id);
    }
    send(client.router, req.body(Body::from(data)).unwrap()).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn chunk_slots_follow_the_authenticated_editor(pool: DbPool) {
    let (folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = sessions_with_storage(pool, Some((storage, LIMIT as u64))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let editor = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let goal = format!("/api/v1/goals/{}", crate::projects::goal(&owner).await);
    crate::sharing::join(&owner, &editor, &goal, "root", "editor").await;
    let files = format!("{goal}/attachments");
    let first = chunk(&editor, &files, None, 0, b"abc").await;
    assert_eq!(first.status, StatusCode::NO_CONTENT);
    assert_eq!(
        chunk(&editor, &files, None, 0, b"def").await.status,
        StatusCode::NO_CONTENT
    );
    failure(
        &chunk(&editor, &files, None, 0, b"xyz").await,
        StatusCode::TOO_MANY_REQUESTS,
        "UPLOAD_BUSY",
    );
    let id = first.headers["upload-id"].to_str().unwrap();
    assert_eq!(
        chunk(&owner, &files, Some(id), 3, b"def").await.status,
        StatusCode::NOT_FOUND
    );
    let stalled = editor
        .headers_only(
            request("POST", &files)
                .header(CONTENT_TYPE, "multipart/form-data; boundary=boundary")
                .header("upload-length", "6")
                .header("upload-offset", "3")
                .header("upload-id", id),
        )
        .await;
    let upload = chunk(&owner, &files, None, 0, b"uvwxyz");
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), upload)
        .await
        .unwrap();
    assert_eq!(result.status, StatusCode::CREATED);
    drop(stalled);
    let retry = chunk(&editor, &files, Some(id), 3, b"def").await;
    assert_eq!(retry.status, StatusCode::CREATED);
    drop(router);
    fs::remove_dir_all(folder).await.unwrap();
}

async fn verify_chunks(owner: &Client<'_>, other: &Client<'_>, path: &str, different: &str) {
    let first = chunk(owner, path, None, 0, b"abc").await;
    assert_eq!(first.status, StatusCode::NO_CONTENT);
    assert_eq!(first.headers["upload-offset"], "3");
    let id = Some(first.headers["upload-id"].to_str().unwrap());
    assert_eq!(
        chunk(owner, path, None, 3, b"def").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        chunk(owner, path, id, 2, b"def").await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        chunk(other, path, id, 3, b"def").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        chunk(owner, different, id, 3, b"def").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        chunk(owner, path, id, 3, b"defg").await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let last = chunk(owner, path, id, 3, b"def").await;
    assert_eq!(last.status, StatusCode::CREATED);
    let item = last.headers[LOCATION].to_str().unwrap();
    downloaded(owner, item, b"abcdef", FIRST, "file").await;
    assert_eq!(
        chunk(owner, path, id, 3, b"def").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        remove(owner, item, FIRST).await.status,
        StatusCode::NO_CONTENT
    );
}
