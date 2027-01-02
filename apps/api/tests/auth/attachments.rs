//! Uploads and downloads run on a device. Only sealed files reach the server.
#[path = "attachments/quota.rs"]
mod quota;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, ETAG, LOCATION};
use milestones_api::LocalAttachments;
use milestones_database::{DbPool, operations::migrate};
use serde_json::{Value, json};
use tokio::fs;
use uuid::Uuid;

use crate::backups::preview_after;
use crate::encrypted::{ask, code, create, line, me, start};
use crate::resources::{Client, FIRST, raw_sessions_with_storage};
use crate::sealed::{DeviceFixture, Fixture, response, seal_file, send_file};
use crate::{Reply, data, read, request, send};

const TASK: &str = "/api/v1/projects/{projectId}/tasks/{taskId}";
const ID: &str = "018d0000-0000-7000-8000-000000000001";
const SECOND: &str = "\"2\"";
const LIMIT: usize = 75_000;

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn multipart_chunks_and_thumbnail_routes_are_retired(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let token = data(&user, "token");
    let openapi = read(&router, "/doc", None).await.body;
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
        assert!(openapi["paths"][&collection].is_null());
        assert!(openapi["paths"][&item].is_null());
        for chunks in [false, true] {
            let mut req = request("POST", &path)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header(CONTENT_TYPE, "multipart/form-data; boundary=boundary");
            if chunks {
                req = req
                    .header("upload-length", "6")
                    .header("upload-offset", "0");
            }
            let body = Body::from(
                "--boundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"x\"\r\n\r\nabc\r\n--boundary--\r\n",
            );
            let reply = send(&router, req.body(body).unwrap()).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND);
            assert!(!reply.headers.contains_key("upload-id"));
        }
        let item = format!("{path}/{ID}");
        for url in [&path, &item, &format!("{item}?thumbnail=true")] {
            assert_eq!(
                read(&router, url, Some(token)).await.status,
                StatusCode::NOT_FOUND
            );
        }
    }
    assert!(openapi["components"]["schemas"]["UploadAttachment"].is_null());
    let (engine, _) = start(&line(&router, &user, false), &user).await;
    let goal = create(&engine, "/api/v1/goals", json!({"title":"School"})).await;
    let reply = engine
        .upload(
            &format!("/api/v1/goals/{goal}/attachments"),
            "x",
            "text/plain",
            b"x",
        )
        .await;
    assert_eq!(reply.status, 503);
    assert_eq!(reply.code(), Some("ATTACHMENTS_UNAVAILABLE"));
}

#[track_caller]
fn failure(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status, "{}", reply.body);
    assert_eq!(reply.body["code"], code);
}

async fn invalid(client: &DeviceFixture<'_>, path: &str) {
    // The wire limit allows for the sealed header and one tag per frame.
    let oversized = client.upload(path, "image", &vec![1; LIMIT + 128]).await;
    failure(
        &oversized,
        StatusCode::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
    );
    for name in ["../x", ""] {
        failure(
            &client.upload(path, name, b"").await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    assert_eq!(client.get(path).await.body, json!({"items":[],"total":0}));
}

async fn downloaded(client: &DeviceFixture<'_>, path: &str, bytes: &[u8], name: &str, media: &str) {
    let file = client.device.download(path).await.expect("decrypted file");
    assert_eq!(file.file_name, name);
    assert_eq!(file.media_type, media);
    assert_eq!(file.bytes, bytes);
}

async fn remove(client: &DeviceFixture<'_>, path: &str, tag: &str) -> Reply {
    client.write("DELETE", path, Some(tag), Value::Null).await
}

async fn rename_file(owner: &DeviceFixture<'_>, path: &str, rename: Value) {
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

async fn created_path(owner: &DeviceFixture<'_>, collection: &str, bytes: &[u8]) -> String {
    let created = response(
        owner
            .device
            .upload(collection, "café.png", "image/png", bytes)
            .await,
    );
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    assert_eq!(created.headers[ETAG], FIRST);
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

async fn lifecycle(
    owner: &DeviceFixture<'_>,
    other: &DeviceFixture<'_>,
    collection: &str,
    sibling: &str,
) {
    let bytes = vec![0xff; LIMIT];
    let path = created_path(owner, collection, &bytes).await;
    let (_, item_id) = path.rsplit_once('/').expect("attachment ID");
    downloaded(owner, &path, &bytes, "café.png", "image/png").await;
    let wrong = format!("{sibling}/{item_id}");
    for (reader, url) in [(other, &path), (owner, &wrong)] {
        assert_eq!(code(reader.device.download(url).await), "ENTITY_NOT_FOUND");
    }
    let rename = json!({"fileName":"new name"});
    for reply in [
        other.get(collection).await,
        other.upload(collection, "x", b"").await,
        other
            .write("PATCH", &path, Some(FIRST), rename.clone())
            .await,
        remove(other, &path, FIRST).await,
        remove(owner, &wrong, FIRST).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
    rename_file(owner, &path, rename).await;
    downloaded(owner, &path, &bytes, "new name", "image/png").await;
    assert_eq!(
        remove(owner, &path, SECOND).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(code(owner.device.download(&path).await), "ENTITY_NOT_FOUND");
    assert_eq!(
        owner.get(collection).await.body,
        json!({"items":[],"total":0})
    );
}

async fn interrupted_promotion(
    storage: &LocalAttachments,
    root: &std::path::Path,
    owner: Uuid,
    id: Uuid,
) {
    let published = root.join(format!("{owner}.{id}"));
    let pending = root.join(format!("{owner}.{id}.pending"));
    let sealed = fs::read(&published).await.expect("published ciphertext");
    assert!(!sealed.windows(5).any(|window| window == b"child"));
    fs::rename(&published, &pending)
        .await
        .expect("pending only");
    fs::write(&published, b"unrelated")
        .await
        .expect("unexpected destination");
    storage.reconcile().await.expect("retry without clobbering");
    assert_eq!(fs::read(&published).await.expect("unchanged"), b"unrelated");
    assert_eq!(fs::read(&pending).await.expect("retained"), sealed);
    fs::remove_file(&published).await.expect("remove collision");
    storage.reconcile().await.expect("finish promotion");
    assert_eq!(fs::read(&published).await.expect("promoted"), sealed);
    fs::hard_link(&published, &pending)
        .await
        .expect("both names after a crash");
    storage
        .reconcile()
        .await
        .expect("finish interrupted unlink");
    assert!(!fs::try_exists(pending).await.expect("pending link"));
    assert_eq!(fs::read(&published).await.expect("preserved"), sealed);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn stores_scoped_files_and_reconciles_deletions(pool: DbPool) {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), LIMIT as u64))).await;
    let (device, keys) = start(&line(&router, &user, false), &user).await;
    let (other_device, _) = start(&line(&router, &admin, false), &admin).await;
    let owner = DeviceFixture {
        device: &device,
        session: &user,
    };
    let other = DeviceFixture {
        device: &other_device,
        session: &admin,
    };
    let garden = create(&device, "/api/v1/projects", json!({"title":"Garden"}))
        .await
        .parse::<Uuid>()
        .expect("project ID");
    let add = async |collection: String, title: &str| {
        let reply = ask(&device, "POST", &collection, "1", json!({"title":title})).await;
        format!("{collection}/{}", data(&reply, "id"))
    };
    let task = add(format!("/api/v1/projects/{garden}/tasks"), "Plant").await;
    let leaf = add(format!("{task}/subtasks"), "Sow").await;
    let goal_id = create(&device, "/api/v1/goals", json!({"title":"Harvest"})).await;
    let goal = format!("/api/v1/goals/{goal_id}");
    let goal_files = format!("{goal}/attachments");
    let parent = format!("{task}/attachments");
    let child = format!("{leaf}/attachments");
    invalid(&owner, &goal_files).await;
    lifecycle(&owner, &other, &goal_files, &parent).await;
    invalid(&owner, &parent).await;
    lifecycle(&owner, &other, &parent, &child).await;
    lifecycle(&owner, &other, &child, &parent).await;
    // The grace period protects a file between its upload and the record write.
    let account = me(&user).id;
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let spaces = client.get("/api/v1/sealed/spaces").await;
    assert_eq!(spaces.status, StatusCode::OK);
    let history = spaces.body["data"]["spaces"]
        .as_array()
        .expect("account spaces")
        .iter()
        .find(|row| row["id"] == account.to_string())
        .expect("private space")["history"]
        .as_str()
        .expect("account history");
    let sealed = seal_file(&keys, &Uuid::now_v7().to_string(), b"unreferenced upload");
    let uploaded = send_file(
        &client,
        &format!("/api/v1/sealed/spaces/{account}/files?accountHistory={history}"),
        &sealed,
    )
    .await;
    assert_eq!(uploaded.status, StatusCode::CREATED, "{}", uploaded.body);
    let staged = root.join(format!("{account}.{}", data(&uploaded.body, "id")));
    storage.reconcile().await.expect("preserve recent uploads");
    assert_eq!(fs::read(&staged).await.expect("recent upload"), sealed);
    assert_eq!(std::fs::read_dir(&root).expect("root").count(), 3);
    age_files(&pool).await;
    storage
        .reconcile()
        .await
        .expect("retire unreferenced uploads");
    assert!(!fs::try_exists(staged).await.expect("staged upload"));
    assert_eq!(std::fs::read_dir(&root).expect("root").count(), 2);
    let first = owner.upload(&parent, "empty.txt", b"").await;
    let second = owner.upload(&child, "child.txt", b"child").await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    assert_eq!(first.body["data"].get("goalId"), Some(&Value::Null));
    let plan = owner.upload(&goal_files, "plan.txt", b"goal").await;
    assert_eq!(plan.status, StatusCode::CREATED);
    assert_eq!(plan.body["data"]["goalId"], goal_id);
    for key in ["projectId", "taskId", "subtaskId"] {
        assert_eq!(plan.body["data"].get(key), Some(&Value::Null));
    }
    let goal_file = format!("{goal_files}/{}", data(&plan.body, "id"));
    let task_file = format!("{parent}/{}", data(&first.body, "id"));
    let leaf_file = format!("{child}/{}", data(&second.body, "id"));
    let file: Uuid = sqlx::query_scalar(
        "SELECT file_id FROM sealed_records
         WHERE space_id=$1 AND id=$2::uuid AND kind='attachment'",
    )
    .bind(garden)
    .bind(data(&second.body, "id"))
    .fetch_one(&pool)
    .await
    .expect("file ID");
    age_files(&pool).await;
    interrupted_promotion(&storage, &root, account, file).await;
    storage.reconcile().await.expect("reconcile live files");
    downloaded(&owner, &goal_file, b"goal", "plan.txt", "text/plain").await;
    let preview = preview_after(&device, "adding goal, task and subtask attachments").await;
    assert_eq!((preview.goals, preview.attachments), (1, 3));
    assert_eq!(
        remove(&owner, &goal, FIRST).await.status,
        StatusCode::NO_CONTENT
    );
    failure(
        &owner.get(&goal_files).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    assert_eq!(code(device.download(&goal_file).await), "ENTITY_NOT_FOUND");
    failure(
        &owner.upload(&goal_files, "late", b"x").await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    downloaded(&owner, &task_file, b"", "empty.txt", "text/plain").await;
    downloaded(&owner, &leaf_file, b"child", "child.txt", "text/plain").await;
    assert_eq!(
        remove(&owner, &task, SECOND).await.status,
        StatusCode::NO_CONTENT
    );
    for path in [&task_file, &leaf_file] {
        assert_eq!(code(device.download(path).await), "ENTITY_NOT_FOUND");
    }
    let preview = preview_after(&device, "deleting a goal and nested work with attachments").await;
    assert_eq!((preview.goals, preview.attachments), (0, 0));
    drop(device);
    drop(other_device);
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

async fn age_files(pool: &DbPool) {
    sqlx::query("UPDATE sealed_files SET created_at=now()-interval '2 days'")
        .execute(pool)
        .await
        .expect("pass the upload grace period");
}
