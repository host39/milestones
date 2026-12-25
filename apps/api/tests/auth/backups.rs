#[path = "backups/device.rs"]
mod device;
#[path = "backups/encrypted.rs"]
mod encrypted;
#[path = "backups/held.rs"]
mod held;
#[path = "backups/limits.rs"]
mod limits;
#[path = "backups/merge.rs"]
mod merge;
#[path = "backups/replace.rs"]
mod replace;

use std::io::{Cursor, Read};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use age::scrypt::Identity;
use age::secrecy::SecretString;
use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::StatusCode;
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION,
    X_CONTENT_TYPE_OPTIONS,
};
use http_body_util::BodyExt;
use milestones_api::LocalAttachments;
use milestones_api::helpers::jobs::Runner;
use milestones_core::{AppLink, BoxError, Edit, LinkApp, LinkChange, WorkParent, WorkService};
use milestones_database::repositories::{PgBackupRepository, PgWorkRepository};
use milestones_database::{DbPool, operations::migrate};
use rsauth::testing::Fakes;
use rsauth::{AuthConfig, RsAuth};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio::time::{sleep, timeout};
use tower::ServiceExt;
use uuid::Uuid;
use zip::ZipArchive;

use crate::attachments::upload;
pub(crate) use crate::backups::merge::{export, preview};
use crate::resources::{Client, FIRST, sessions_with_storage};
use crate::tasks::{FOURTH, SECOND, THIRD, create_item, project};
use crate::{PASSWORD, data, request, send, unauthorized};

const PATH: &str = "/api/v1/backups";
const CURRENT: &str = "/api/v1/backups/current";
const AUDIT: &str = "/api/v1/admin/audit";
const IMAGE: &[u8] = b"raw\0image\xff";

// Separate test routers share one process-wide encryption slot. Lock once per
// fixture so password operations in independent tests stay serialized.
static ENCRYPTION_FIXTURE: Mutex<()> = Mutex::const_new(());

pub async fn anonymous(router: &Router, openapi: &Value) {
    assert_eq!(
        openapi["paths"][AUDIT]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );
    unauthorized(&crate::read(router, AUDIT, None).await);
    for (method, suffix) in [
        ("post", ""),
        ("get", "/current"),
        ("post", "/preview"),
        ("post", "/merge"),
        ("post", "/preview/encrypted"),
        ("post", "/merge/encrypted"),
        ("post", "/replace"),
        ("post", "/replace/encrypted"),
        ("get", "/{backupId}"),
        ("get", "/{backupId}/download"),
        ("post", "/{backupId}/download"),
    ] {
        let path = format!("{PATH}{suffix}");
        assert_eq!(
            openapi["paths"][&path][method]["security"],
            json!([{"bearerAuth":[]}])
        );
        let path = path.replace("{backupId}", &Uuid::now_v7().to_string());
        let req = request(&method.to_uppercase(), &path)
            .body(Body::empty())
            .expect("request");
        unauthorized(&send(router, req).await);
    }
}

async fn team_options(client: &Client<'_>, parent: &str, revision: &str) -> (String, String) {
    let (path, field) = create_item(
        client,
        &format!("{parent}/fields"),
        revision,
        json!({"title":"Team","type":"singleSelect"}),
    )
    .await;
    let options = client
        .write(
            "PUT",
            &format!("{path}/options"),
            Some(FIRST),
            json!({
                "options":[
                    {"name":"Red","color":[255,0,0],"description":""},
                    {"name":"Blue","color":[0,0,255],"description":"Support"}
                ]
            }),
        )
        .await;
    assert_eq!(options.status, StatusCode::OK);
    let selected = options.body["data"]["options"][1]["id"]
        .as_str()
        .expect("option ID");
    (data(&field, "id").to_owned(), selected.to_owned())
}

async fn sprints(client: &Client<'_>, parent: &str, revision: &str) -> (String, String) {
    let (path, field) = create_item(
        client,
        &format!("{parent}/fields"),
        revision,
        json!({"title":"Sprint","type":"iteration"}),
    )
    .await;
    let cycles = client
        .write(
            "POST",
            &format!("{path}/iterations"),
            Some(FIRST),
            json!({
                "firstDate":"2024-02-28","durationDays":2,"count":2,"breakDays":1
            }),
        )
        .await;
    assert_eq!(cycles.status, StatusCode::CREATED);
    let selected = cycles.body["data"]["iterations"][0]["id"]
        .as_str()
        .expect("iteration ID");
    let renamed = client
        .write(
            "PUT",
            &format!("{path}/iterations/{selected}"),
            Some(SECOND),
            json!({"name":"Seed sprint","durationDays":2}),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK);
    (data(&field, "id").to_owned(), selected.to_owned())
}

async fn fixture(owner: &Client<'_>) {
    let parent = project(owner).await;
    let (task, _) = create_item(
        owner,
        &format!("{parent}/tasks"),
        FIRST,
        json!({"title":"Seedlings"}),
    )
    .await;
    let (_, field) = create_item(
        owner,
        &format!("{parent}/fields"),
        SECOND,
        json!({"title":"Cost","type":"number"}),
    )
    .await;
    let path = format!("{task}/fields/{}", data(&field, "id"));
    let saved = owner
        .write_value(
            "PUT",
            &path,
            FIRST,
            "1",
            json!({"type":"number","value":2.5}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK);
    let (field_id, option_id) = team_options(owner, &parent, THIRD).await;
    let selected = owner
        .write_value(
            "PUT",
            &format!("{task}/fields/{field_id}"),
            SECOND,
            "2",
            json!({"type":"singleSelect","value":option_id}),
        )
        .await;
    assert_eq!(selected.status, StatusCode::OK);
    let (field_id, iteration_id) = sprints(owner, &parent, FOURTH).await;
    let assigned = owner
        .write_value(
            "PUT",
            &format!("{task}/fields/{field_id}"),
            THIRD,
            "3",
            json!({"type":"iteration","value":iteration_id}),
        )
        .await;
    assert_eq!(assigned.status, StatusCode::OK);
    let photo = upload(owner, &format!("{task}/attachments"), "photo.png", IMAGE).await;
    assert_eq!(photo.status, StatusCode::CREATED);
}

fn inspect_fields(data: &Value) {
    let lookup = |collection: &str, kind: &str| {
        data[collection]
            .as_array()
            .expect("collection")
            .iter()
            .find(|item| item["fieldType"] == kind)
            .expect("field type")
    };
    assert_eq!(lookup("fields", "number")["title"], "Cost");
    let cost = lookup("fieldValues", "number");
    assert_eq!(cost["numberValue"], 2.5);
    assert_eq!(cost.get("optionId"), Some(&Value::Null));
    assert_eq!(cost.get("iterationId"), Some(&Value::Null));
    let sprint = lookup("fields", "iteration");
    let assignment = lookup("fieldValues", "iteration");
    assert!(assignment["iterationId"].is_string());
    assert_eq!(assignment.get("optionId"), Some(&Value::Null));
    assert_eq!(assignment["fieldId"], sprint["id"]);
    assert_eq!(
        data["fieldIterations"][0],
        json!({
            "id":assignment["iterationId"],"projectId":sprint["projectId"],"fieldId":sprint["id"],
            "fieldType":"iteration","ordinal":1,"firstDate":"2024-02-28","lastDate":"2024-02-29","durationDays":2,"name":"Seed sprint"
        })
    );
    assert_eq!(data["fieldIterations"][1]["firstDate"], "2024-03-02");
    assert!(data["fieldIterations"][1]["name"].is_null());
    let team = lookup("fields", "single_select");
    let selected = lookup("fieldValues", "single_select");
    assert_eq!(selected["taskId"], data["tasks"][0]["id"]);
    assert_eq!(selected["fieldId"], team["id"]);
    let options = &data["fieldOptions"];
    assert_eq!(options[0]["name"], "Red");
    assert!(selected["optionId"].is_string());
    assert_eq!(
        options[1],
        json!({
            "id":selected["optionId"], "projectId":team["projectId"], "fieldId":team["id"],
            "fieldType":"single_select", "sortOrder":1, "name":"Blue", "color":255, "description":"Support"
        })
    );
}

fn inspect(bytes: &[u8], token: &str) -> Result<(), BoxError> {
    let preview = milestones_backup::preview(Cursor::new(bytes)).expect("valid export");
    assert_eq!(
        (preview.projects, preview.tasks, preview.attachments),
        (1, 1, 1)
    );
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(zip.len(), 3);
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    assert_eq!(manifest["format"], "milestones-backup");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["includeAttachments"], true);
    assert_eq!(manifest.get("projects"), Some(&Value::Null));
    assert_eq!(manifest["counts"]["projects"], 1);
    assert_eq!(manifest["counts"]["tombstones"], 1);
    assert_eq!(manifest["counts"]["fieldOptions"], 2);
    assert_eq!(manifest["counts"]["fieldValues"], 3);
    assert_eq!(manifest["counts"]["fieldIterations"], 2);
    let mut text = String::new();
    zip.by_name("data.json")?.read_to_string(&mut text)?;
    assert!(text.starts_with("{\n  \""));
    for secret in [
        token,
        PASSWORD,
        "other-private-title",
        "private-removed-goal",
        "security_audit",
        "peerAddress",
        "ownerId",
        "scheduled_jobs",
        "attachment_storage",
        "ai_providers",
        "sealed_key",
        "sealedKey",
        crate::providers::MODEL,
        crate::providers::SECRET,
    ] {
        assert!(!text.contains(secret));
        assert!(!manifest.to_string().contains(secret));
    }
    assert_eq!(
        manifest["data"]["sha256"],
        hex::encode(Sha256::digest(text.as_bytes()))
    );
    assert_eq!(manifest["data"]["size"], text.len());
    let data: Value = serde_json::from_str(&text)?;
    assert_eq!(data["tasks"][0]["title"], "Seedlings");
    assert_eq!(data["tombstones"][0]["kind"], "goal");
    inspect_fields(&data);
    assert!(
        data["activity"]
            .as_array()
            .expect("activity")
            .iter()
            .any(|item| item["customFields"] == true)
    );
    let photo = &data["attachments"][0];
    let path = format!("attachments/{}.png", photo["id"].as_str().expect("id"));
    assert_eq!(manifest["attachments"][0]["path"], path);
    assert_eq!(photo["sha256"], hex::encode(Sha256::digest(IMAGE)));
    let mut image = Vec::new();
    zip.by_name(&path)?.read_to_end(&mut image)?;
    assert_eq!(image, IMAGE);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_downloads_complete_archive(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) = crate::resources::sessions_with_config(
        pool.clone(),
        Some((storage.clone(), 1024)),
        crate::providers::configured(None),
    )
    .await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    fixture(&owner).await;
    let removed = owner
        .write(
            "POST",
            "/api/v1/goals",
            None,
            json!({"title":"private-removed-goal"}),
        )
        .await;
    assert_eq!(removed.status, StatusCode::CREATED);
    let deleted = owner
        .write(
            "DELETE",
            removed.headers[LOCATION].to_str()?,
            Some(FIRST),
            Value::Null,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let private = other
        .write(
            "POST",
            "/api/v1/projects",
            None,
            json!({"title":"other-private-title"}),
        )
        .await;
    assert_eq!(private.status, StatusCode::CREATED);
    team_options(&other, private.headers[LOCATION].to_str()?, FIRST).await;
    sprints(&other, private.headers[LOCATION].to_str()?, SECOND).await;
    let invalid = owner
        .write("POST", PATH, None, json!({"ownerId":"other"}))
        .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let absent = owner.get(CURRENT).await;
    assert_eq!(absent.status, StatusCode::OK);
    assert_eq!(absent.body, json!({"data": null}));
    let req = request("POST", PATH)
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header("x-forwarded-for", "203.0.113.17")
        .header(CONTENT_TYPE, "application/json")
        .header("origin", "http://localhost:4000")
        .body(Body::from("{}"))?;
    let accepted = send(&router, req).await;
    assert_eq!(accepted.status, StatusCode::ACCEPTED);
    let current = owner.get(CURRENT).await;
    assert_eq!(current.status, StatusCode::OK);
    assert_eq!(current.body, accepted.body);
    assert_eq!(current.body["data"]["selectedProjects"], Value::Null);
    assert_eq!(current.body["data"]["includeAttachments"], true);
    assert!(
        data(&current.body, "requestedAt")
            .parse::<jiff::Timestamp>()
            .is_ok()
    );
    assert_eq!(current.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(other.get(CURRENT).await.body, json!({"data": null}));
    let path = accepted.headers[LOCATION].to_str()?;
    let download = format!("{path}/download");
    assert_eq!(
        owner
            .write("POST", PATH, None, json!({"includeAttachments":true}))
            .await
            .body,
        accepted.body
    );
    assert_eq!(owner.get(&download).await.status, StatusCode::CONFLICT);
    denied_download(&owner, &download, StatusCode::CONFLICT).await;
    assert_eq!(other.get(path).await.status, StatusCode::NOT_FOUND);

    let repo = PgBackupRepository::new(pool.clone());
    let interrupted = repo.claim(Uuid::now_v7()).await?.expect("due");
    run_export(pool.clone(), storage, &owner, path).await?;
    assert_eq!(owner.get(CURRENT).await.body, owner.get(path).await.body);
    assert!(!repo.publish(&interrupted, 1).await?);
    audit_events(&owner, &other, &user["data"]["user"]["id"]).await;
    assert_eq!(other.get(&download).await.status, StatusCode::NOT_FOUND);
    denied_download(&other, &download, StatusCode::NOT_FOUND).await;
    let next = owner.write("POST", PATH, None, json!({})).await;
    assert_eq!(next.status, StatusCode::ACCEPTED);
    assert_eq!(owner.get(CURRENT).await.body, next.body);
    let failed = repo.claim(Uuid::now_v7()).await?.expect("replacement");
    repo.fail(&failed, None).await?;
    let req = request("GET", &download)
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .body(Body::empty())?;
    let response = router.clone().oneshot(req).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "application/zip");
    assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
    let _encryption = ENCRYPTION_FIXTURE.lock().await;
    let encrypted = protected_download(&owner, &download).await?;
    // Simulate retirement between opening the streams and consuming them.
    retire(&pool, &root, &repo, interrupted.id).await?;
    assert_eq!(owner.get(path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(owner.get(&download).await.status, StatusCode::NOT_FOUND);
    denied_download(&owner, &download, StatusCode::NOT_FOUND).await;
    let bytes = response.into_body().collect().await?.to_bytes();
    let envelope = encrypted.collect().await?.to_bytes();
    encrypted::preview(&owner, &envelope, &bytes).await?;
    let decrypted = tokio::task::spawn_blocking(move || decrypt(&envelope)).await??;
    assert_eq!(decrypted.as_slice(), &bytes[..]);
    inspect(&bytes, owner.token)?;
    let stalled = other
        .headers_only(
            request("POST", "/api/v1/backups/merge").header(CONTENT_TYPE, "application/zip"),
        )
        .await;
    timeout(
        Duration::from_secs(5),
        preview_upload(&owner, &root, &bytes),
    )
    .await??;
    drop(stalled);
    encrypted::restore(
        &other,
        &bytes,
        &admin["data"]["user"]["id"],
        &user["data"]["user"]["id"],
    )
    .await?;
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

async fn preview_upload(
    owner: &Client<'_>,
    root: &std::path::Path,
    bytes: &[u8],
) -> Result<(), BoxError> {
    let before = owner.get("/api/v1/changes").await.body;
    let overlap = merge::merge(owner, bytes).await;
    assert_eq!(overlap.status, StatusCode::CONFLICT);
    assert_eq!(overlap.body["code"], "BACKUP_CONFLICT");
    let request_zip = || {
        request("POST", "/api/v1/backups/preview")
            .header(AUTHORIZATION, format!("Bearer {}", owner.token))
            .header(CONTENT_TYPE, "application/zip")
    };
    let invalid = send(
        owner.router,
        request_zip().body(Body::from("private-sentinel"))?,
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert!(!invalid.body.to_string().contains("private-sentinel"));
    let oversized = send(
        owner.router,
        request_zip()
            .header("content-length", "1073741825")
            .body(Body::empty())?,
    )
    .await;
    assert_eq!(oversized.status, StatusCode::PAYLOAD_TOO_LARGE);
    let wrong = owner
        .write("POST", "/api/v1/backups/preview", None, json!({}))
        .await;
    assert_eq!(wrong.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let frames = bytes
        .chunks(128)
        .map(|chunk| Ok::<_, std::io::Error>(chunk.to_vec()))
        .collect::<Vec<_>>();
    let body = Body::from_stream(futures_util::stream::iter(frames));
    let reply = send(owner.router, request_zip().body(body)?).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    let summary = &reply.body["data"];
    assert_eq!(summary["projects"], 1);
    assert_eq!(summary["tasks"], 1);
    assert_eq!(summary["attachments"], 1);
    assert_eq!(owner.get("/api/v1/changes").await.body, before);
    for entry in std::fs::read_dir(root)? {
        assert!(
            !entry?
                .file_name()
                .to_string_lossy()
                .starts_with(".preview-")
        );
    }
    Ok(())
}

async fn audit_events(owner: &Client<'_>, admin: &Client<'_>, actor: &Value) {
    let denied = owner.get(AUDIT).await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    assert_eq!(denied.headers[CACHE_CONTROL], "private, no-store");
    let page = admin.get(&format!("{AUDIT}?limit=1")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(page.body["total"], 2);
    let success = &page.body["items"][0];
    assert!(success["occurredAt"].as_str().expect("UTC").ends_with('Z'));
    assert_eq!(
        success,
        &json!({"occurredAt":success["occurredAt"],"actorId":actor,
        "peerAddress":"192.0.2.1","eventType":"backup.export","outcome":"succeeded"})
    );
    let older = admin.get(&format!("{AUDIT}?offset=1")).await;
    let accepted = &older.body["items"][0];
    assert_eq!(&accepted["actorId"], actor);
    assert_eq!(accepted["eventType"], "backup.export.requested");
    assert_eq!(accepted["peerAddress"], "192.0.2.1");
    assert_eq!(accepted["outcome"], "accepted");
    let filtered = admin
        .get(&format!("{AUDIT}?eventType=backup.export.requested"))
        .await;
    assert_eq!(filtered.body, json!({"total":1,"items":[accepted]}));
    for invalid in [
        "limit=0",
        "limit=101",
        "eventType=login",
        "actorId=other",
        "offset=-1",
    ] {
        assert_eq!(
            admin.get(&format!("{AUDIT}?{invalid}")).await.status,
            StatusCode::BAD_REQUEST
        );
    }
}

pub(super) async fn run_export(
    pool: DbPool,
    storage: Arc<LocalAttachments>,
    owner: &Client<'_>,
    path: &str,
) -> Result<(), BoxError> {
    wait_for_export(pool, storage, owner, path, "ready", Duration::from_secs(8)).await
}

async fn wait_for_export(
    pool: DbPool,
    storage: Arc<LocalAttachments>,
    owner: &Client<'_>,
    path: &str,
    state: &str,
    deadline: Duration,
) -> Result<(), BoxError> {
    let auth = RsAuth::builder()
        .ports(Fakes::new().ports())
        .config(
            AuthConfig::builder()
                .encryption(
                    rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                        .expect("test encryption key"),
                )
                .public_url(crate::SERVER)
                .opaque_setup(Fakes::SETUP)
                .setup_token("test-only-setup-token")
                .build()?,
        )
        .build()
        .await?;
    let (_stop, shutdown) = tokio::sync::watch::channel(false);
    let runner = Runner::start(pool, &auth, Some(storage), 90, shutdown);
    timeout(deadline, async {
        loop {
            let job = owner.get(path).await;
            if job.body["data"]["status"] == state {
                break;
            }
            assert_ne!(job.body["data"]["status"], "failed", "{}", job.body);
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await?;
    runner.stop().await;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn exceeding_the_attachment_limit_reports_why_without_retrying(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, _) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let goal = Uuid::parse_str(&crate::projects::goal(&owner).await)?;
    sqlx::query(
        "WITH rows AS (
           INSERT INTO records (owner_id, id, kind, created_at, updated_at)
           SELECT g.owner_id, uuidv7(), 'attachment', 1, 1 FROM goals g
           CROSS JOIN generate_series(1, 257) WHERE g.id = $1 RETURNING owner_id, id
         )
         INSERT INTO attachments (owner_id, id, file_id, goal_id, byte_size, file_name, media_type)
         SELECT owner_id, id, uuidv7(), $1, 1, 'sample.png', 'image/png' FROM rows",
    )
    .bind(goal)
    .execute(&pool)
    .await?;
    let queued = owner.write("POST", PATH, None, json!({})).await;
    assert_eq!(queued.status, StatusCode::ACCEPTED, "{}", queued.body);
    let path = queued.headers[LOCATION].to_str()?;
    wait_for_export(
        pool.clone(),
        storage,
        &owner,
        path,
        "failed",
        Duration::from_secs(8),
    )
    .await?;
    let failed = owner.get(path).await;
    assert_eq!(failed.body["data"]["failureReason"], "files");
    let attempts: i32 = sqlx::query_scalar("SELECT attempts FROM backup_exports WHERE id = $1")
        .bind(Uuid::parse_str(data(&failed.body, "id"))?)
        .fetch_one(&pool)
        .await?;
    assert_eq!(attempts, 1);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

async fn retire(
    pool: &DbPool,
    root: &std::path::Path,
    repo: &PgBackupRepository,
    id: Uuid,
) -> Result<(), BoxError> {
    let artifact: Uuid = sqlx::query_scalar(
        "DELETE FROM backup_exports WHERE id = $1 AND state = 'ready' RETURNING artifact",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    assert!(repo.retired().await?.contains(&artifact));
    tokio::fs::remove_file(root.join(format!(".backup-{artifact}.zip"))).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn one_database_rejects_a_second_writable_root(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let other = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let original = LocalAttachments::open(&root, pool.clone()).await?;
    assert!(LocalAttachments::open(&other, pool.clone()).await.is_err());
    drop(original);
    assert!(LocalAttachments::open(&other, pool.clone()).await.is_err());
    drop(LocalAttachments::open(&root, pool).await?);
    tokio::fs::remove_dir_all(root).await?;
    tokio::fs::remove_dir_all(other).await?;
    Ok(())
}

fn project_id(path: &str) -> &str {
    path.rsplit('/').next().expect("project ID")
}

// Seed through the same scoped domain service until link routes are exposed.
async fn app_link(pool: &DbPool, path: &str, app: LinkApp, remote: &str) {
    let id = Uuid::parse_str(project_id(path)).unwrap();
    let (owner, project_id, task, revision, at): (Uuid, Uuid, Option<Uuid>, i64, i64) =
        sqlx::query_as(
            "SELECT w.owner_id,w.project_id,w.parent_id,r.revision,r.updated_at
            FROM work_items w JOIN records r USING (owner_id,id,kind) WHERE w.id=$1",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    let parent = match task {
        Some(task_id) => WorkParent::Task {
            project_id,
            task_id,
        },
        None => WorkParent::Project(project_id),
    };
    let link = AppLink::new(app, "https://peer.example/suite".into(), remote.into()).unwrap();
    let edit = Edit {
        owner,
        actor: owner,
        id,
        expected_revision: revision,
        at: jiff::Timestamp::from_microsecond(at).unwrap(),
    };
    WorkService::new(Arc::new(PgWorkRepository::new(pool.clone())))
        .change_link(parent, edit, LinkChange::Add(link))
        .await
        .unwrap();
}

async fn group_selected_board(owner: &Client<'_>, project: &str) {
    let page = owner.get(&format!("{project}/views")).await;
    let board = page.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| view["layout"] == "board")
        .unwrap();
    let path = format!("{project}/views/{}", board["id"].as_str().unwrap());
    let saved = owner
        .write(
            "PATCH",
            &path,
            Some(FIRST),
            json!({"boardSwimlane":"priority"}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK);
}

async fn scoped_fixture(
    pool: &DbPool,
    owner: &Client<'_>,
    first: &str,
    second: &str,
    excluded: &str,
) {
    let (task, _) = create_item(
        owner,
        &format!("{first}/tasks"),
        FIRST,
        json!({"title":"Selected"}),
    )
    .await;
    let photo = upload(owner, &format!("{task}/attachments"), "photo.png", IMAGE).await;
    assert_eq!(photo.status, StatusCode::CREATED);
    let (removed, _) = create_item(
        owner,
        &format!("{second}/tasks"),
        FIRST,
        json!({"title":"removed-selected-task"}),
    )
    .await;
    assert_eq!(
        owner
            .write("DELETE", &removed, Some(FIRST), Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    let shared = crate::labels::create(owner, None).await;
    let link = owner
        .write(
            "POST",
            &format!("{task}/label-assignments"),
            None,
            json!({"labelId":shared["id"]}),
        )
        .await;
    assert_eq!(link.status, StatusCode::CREATED);
    let unused = owner
        .write(
            "POST",
            "/api/v1/labels",
            None,
            json!({"name":"Unused","color":[1,2,3]}),
        )
        .await;
    assert_eq!(unused.status, StatusCode::CREATED);
    let (excluded_task, _) = create_item(
        owner,
        &format!("{excluded}/tasks"),
        FIRST,
        json!({"title":"excluded-task"}),
    )
    .await;
    app_link(pool, &task, LinkApp::Taskies, "selected-link").await;
    app_link(
        pool,
        &excluded_task,
        LinkApp::Habits,
        "private-other-project",
    )
    .await;
    for target in [second, excluded] {
        let link = owner
            .write(
                "POST",
                "/api/v1/dependencies",
                None,
                json!({
                    "blocker":{"kind":"project","projectId":project_id(first)},
                    "blocked":{"kind":"project","projectId":project_id(target)}
                }),
            )
            .await;
        assert_eq!(link.status, StatusCode::CREATED);
    }
}

async fn queue_selection(owner: &Client<'_>, selected: &[&str; 2], foreign: &str) -> String {
    let [a, b] = *selected;
    let oversized = (0..101)
        .map(|_| Uuid::now_v7().to_string())
        .collect::<Vec<_>>();
    for invalid in [
        json!({"projectIds":[]}),
        json!({"projectIds":null}),
        json!({"includeAttachments":null}),
        json!({"projectIds":[a,a]}),
        json!({"projectIds":[a,foreign]}),
        json!({"projectIds":["bad"]}),
        json!({"projectIds":["018d0000-0000-4000-8000-000000000001"]}),
        json!({"projectIds":oversized}),
    ] {
        assert_eq!(
            owner.write("POST", PATH, None, invalid).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let queued = owner
        .write(
            "POST",
            PATH,
            None,
            json!({"projectIds":[b,a],"includeAttachments":false}),
        )
        .await;
    assert_eq!(queued.status, StatusCode::ACCEPTED);
    assert_eq!(queued.body["data"]["selectedProjects"], 2);
    assert_eq!(queued.body["data"]["includeAttachments"], false);
    // A matching retry from a new peer must retain the initial request's attribution.
    let body = json!({"projectIds":selected,"includeAttachments":false});
    let retry = request("POST", PATH)
        .extension(ConnectInfo(SocketAddr::from(([192, 0, 2, 42], 3000))))
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header(CONTENT_TYPE, "application/json")
        .header("origin", "http://localhost:4000")
        .body(Body::from(body.to_string()))
        .expect("valid retry");
    let same = send(owner.router, retry).await;
    assert_eq!(same.status, StatusCode::ACCEPTED);
    assert_eq!(same.body, queued.body);
    for different in [
        json!({"includeAttachments":false}),
        json!({"projectIds":selected}),
        json!({"projectIds":[a],"includeAttachments":false}),
    ] {
        let conflict = owner.write("POST", PATH, None, different).await;
        assert_eq!(conflict.status, StatusCode::CONFLICT);
        assert_eq!(conflict.body["code"], "BACKUP_IN_PROGRESS");
    }
    queued.headers[LOCATION].to_str().expect("path").to_owned()
}

async fn inspect_selection(
    owner: &Client<'_>,
    path: &str,
    selected: &[&str; 2],
    goal: &str,
    excluded: &[&str],
) -> Result<(), BoxError> {
    let req = request("GET", &format!("{path}/download"))
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .body(Body::empty())?;
    let response = owner.router.clone().oneshot(req).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await?.to_bytes();
    let preview =
        milestones_backup::preview(Cursor::new(&bytes[..])).expect("valid project selection");
    assert_eq!(
        (
            preview.projects,
            preview.goals,
            preview.tasks,
            preview.attachments
        ),
        (2, 1, 1, 0)
    );
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(zip.len(), 2);
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    assert_eq!(manifest["projects"], json!(selected));
    assert_eq!(manifest["includeAttachments"], false);
    assert_eq!(manifest["attachments"], json!([]));
    let rows: Value = serde_json::from_reader(zip.by_name("data.json")?)?;
    assert_eq!(rows["attachments"], json!([]));
    assert_eq!(rows["tombstones"], json!([]));
    assert!(
        rows["activity"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["deleted"] == false)
    );
    assert_eq!(rows["goals"][0]["id"], goal);
    assert_eq!(rows["labels"][0]["name"], "Review");
    assert_eq!(
        rows["labelAssignments"][0]["labelId"],
        rows["labels"][0]["id"]
    );
    assert_eq!(rows["dependencies"].as_array().unwrap().len(), 1);
    assert_selected_task(&rows);
    let text = rows.to_string();
    for &private in excluded {
        assert!(!text.contains(private));
        assert!(!manifest.to_string().contains(private));
    }
    Ok(())
}

fn assert_selected_task(rows: &Value) {
    assert_eq!(rows["tasks"][0]["title"], "Selected");
    let board = rows["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| {
            view["layout"] == "board" && view["projectId"] == rows["tasks"][0]["projectId"]
        })
        .expect("selected Board");
    assert_eq!(board["boardSwimlane"], "priority");
    assert_eq!(rows["workLinks"].as_array().unwrap().len(), 1);
    assert_eq!(rows["workLinks"][0]["remoteId"], "selected-link");
    assert_eq!(rows["workLinks"][0]["workId"], rows["tasks"][0]["id"]);
}

async fn disappearing_project(
    owner: &Client<'_>,
    repo: &PgBackupRepository,
) -> Result<(), BoxError> {
    let path = project(owner).await;
    let body = json!({"projectIds":[project_id(&path)]});
    assert_eq!(
        owner.write("POST", PATH, None, body.clone()).await.status,
        StatusCode::ACCEPTED
    );
    let removed = owner.write("DELETE", &path, Some(FIRST), Value::Null).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert_eq!(
        owner.write("POST", PATH, None, body).await.status,
        StatusCode::BAD_REQUEST
    );
    let attempt = repo.claim(Uuid::now_v7()).await?.expect("queued");
    assert!(attempt.include_attachments);
    assert!(repo.snapshot(&attempt, tokio::io::sink()).await.is_err());
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn selected_archive_survives_reclaim_and_omits_attachment_data(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let goal = crate::projects::goal(&owner).await;
    let first = crate::projects::create(&owner, &goal).await;
    let second = project(&owner).await;
    let excluded = project(&owner).await;
    let foreign = project(&other).await;
    scoped_fixture(&pool, &owner, &first, &second, &excluded).await;
    group_selected_board(&owner, &first).await;
    let mut selected = [project_id(&first), project_id(&second)];
    selected.sort_unstable();
    let path = queue_selection(&owner, &selected, project_id(&foreign)).await;
    let repo = PgBackupRepository::new(pool.clone());
    let attempt = repo.claim(Uuid::now_v7()).await?.expect("due");
    assert!(!attempt.include_attachments);
    assert_eq!(
        attempt.project_ids,
        Some(selected.map(|s| Uuid::parse_str(s).unwrap()).to_vec())
    );
    run_export(pool, storage, &owner, &path).await?;
    audit_events(&owner, &other, &user["data"]["user"]["id"]).await;
    inspect_selection(
        &owner,
        &path,
        &selected,
        &goal,
        &[
            project_id(&excluded),
            project_id(&foreign),
            "Unused",
            "excluded-task",
            "private-other-project",
            "photo.png",
        ],
    )
    .await?;
    disappearing_project(&owner, &repo).await?;
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

const PASSPHRASE: &str = "  test-only garden 🌱  ";

pub async fn disabled(router: &Router, token: &str) {
    let path = format!("{PATH}/{}/download", Uuid::now_v7());
    let client = Client { router, token };
    denied_download(&client, &path, StatusCode::SERVICE_UNAVAILABLE).await;
    encrypted::disabled(&client).await;
}

async fn denied_download(client: &Client<'_>, path: &str, status: StatusCode) {
    let result = client
        .write("POST", path, None, json!({"password":PASSPHRASE}))
        .await;
    assert_eq!(result.status, status);
    assert_eq!(result.headers[CACHE_CONTROL], "private, no-store");
    assert!(!result.body.to_string().contains("test-only garden"));
}

async fn protected_download(owner: &Client<'_>, path: &str) -> Result<Body, BoxError> {
    for body in [
        json!({}),
        json!({"password":""}),
        json!({"password":null}),
        json!({"password":"x".repeat(1025)}),
        json!({"password":PASSPHRASE,"owner":"other"}),
    ] {
        let rejected = owner.write("POST", path, None, body).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
        assert!(!rejected.body.to_string().contains("test-only garden"));
    }
    denied_download(
        owner,
        &format!("{path}?option=bad"),
        StatusCode::BAD_REQUEST,
    )
    .await;
    let large = owner
        .write("POST", path, None, json!({"password":"x".repeat(65536)}))
        .await;
    assert_eq!(large.status, StatusCode::PAYLOAD_TOO_LARGE);
    let req = request("POST", path)
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"password":PASSPHRASE}).to_string()))?;
    let response = owner.router.clone().oneshot(req).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(headers[CONTENT_TYPE], "application/octet-stream");
    assert_eq!(headers[X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(
        headers[CONTENT_DISPOSITION]
            .to_str()?
            .ends_with(".zip.age\"")
    );
    // The age header, nonce and payload cannot all fit the unpolled queue.
    let second = owner.write("POST", path, None, json!({"password":PASSPHRASE}));
    assert!(timeout(Duration::from_millis(100), second).await.is_err());
    timeout(Duration::from_secs(3), encrypted::while_downloading(owner)).await?;
    Ok(response.into_body())
}

fn decrypt(bytes: &[u8]) -> Result<Vec<u8>, BoxError> {
    assert!(bytes.starts_with(b"age-encryption.org/v1\n"));
    let decryptor = age::Decryptor::new(bytes)?;
    assert!(decryptor.is_scrypt());
    let mut identity = Identity::new(SecretString::from(PASSPHRASE.to_owned()));
    identity.set_max_work_factor(18);
    let mut reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity))?;
    let mut plain = Vec::new();
    reader.read_to_end(&mut plain)?;
    Ok(plain)
}
