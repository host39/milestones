use std::io::{Cursor, Read};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use http_body_util::BodyExt;
use milestones_api::LocalAttachments;
use milestones_api::helpers::jobs::Runner;
use milestones_core::BoxError;
use milestones_database::repositories::PgBackupRepository;
use milestones_database::{DbPool, operations::migrate};
use rsauth::testing::Fakes;
use rsauth::{AuthConfig, RsAuth};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::{sleep, timeout};
use tower::ServiceExt;
use uuid::Uuid;
use zip::ZipArchive;

use crate::attachments::upload;
use crate::resources::{Client, FIRST, sessions_with_storage};
use crate::tasks::{FOURTH, SECOND, THIRD, create_item, project};
use crate::{PASSWORD, data, request, send, unauthorized};

const PATH: &str = "/api/v1/backups";
const IMAGE: &[u8] = b"raw\0image\xff";

pub async fn anonymous(router: &Router, openapi: &Value) {
    for (method, suffix) in [
        ("post", ""),
        ("post", "/preview"),
        ("get", "/{backupId}"),
        ("get", "/{backupId}/download"),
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
        .write(
            "PUT",
            &path,
            Some(FIRST),
            json!({"type":"number","value":2.5}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK);
    let (field_id, option_id) = team_options(owner, &parent, THIRD).await;
    let selected = owner
        .write(
            "PUT",
            &format!("{task}/fields/{field_id}"),
            Some(SECOND),
            json!({"type":"singleSelect","value":option_id}),
        )
        .await;
    assert_eq!(selected.status, StatusCode::OK);
    let (field_id, iteration_id) = sprints(owner, &parent, FOURTH).await;
    let assigned = owner
        .write(
            "PUT",
            &format!("{task}/fields/{field_id}"),
            Some(THIRD),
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
            "fieldType":"iteration","ordinal":1,"firstDate":"2024-02-28","lastDate":"2024-02-29","durationDays":2
        })
    );
    assert_eq!(data["fieldIterations"][1]["firstDate"], "2024-03-02");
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
    let preview = milestones_api::backup::preview(Cursor::new(bytes)).expect("valid export");
    assert_eq!(
        (preview.projects, preview.tasks, preview.attachments),
        (1, 1, 1)
    );
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(zip.len(), 3);
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    assert_eq!(manifest["format"], "milestones-backup");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["counts"]["projects"], 1);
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
        "ownerId",
        "scheduled_jobs",
        "attachment_storage",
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
    migrate::run(&pool).await?;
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
    fixture(&owner).await;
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
    let accepted = owner.write("POST", PATH, None, json!({})).await;
    assert_eq!(accepted.status, StatusCode::ACCEPTED);
    let path = accepted.headers[LOCATION].to_str()?;
    let download = format!("{path}/download");
    assert_eq!(
        owner.write("POST", PATH, None, json!({})).await.body,
        accepted.body
    );
    assert_eq!(owner.get(&download).await.status, StatusCode::CONFLICT);
    assert_eq!(other.get(path).await.status, StatusCode::NOT_FOUND);

    let repo = PgBackupRepository::new(pool.clone());
    let interrupted = repo.claim(Uuid::now_v7()).await?.expect("due");
    run_export(pool.clone(), storage, &owner, path).await?;
    assert!(!repo.publish(&interrupted, 1).await?);
    assert_eq!(other.get(&download).await.status, StatusCode::NOT_FOUND);
    let next = owner.write("POST", PATH, None, json!({})).await;
    assert_eq!(next.status, StatusCode::ACCEPTED);
    let failed = repo.claim(Uuid::now_v7()).await?.expect("replacement");
    repo.fail(&failed).await?;
    let req = request("GET", &download)
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .body(Body::empty())?;
    let response = router.clone().oneshot(req).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "application/zip");
    assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
    // Simulate retirement between opening the stream and consuming it.
    retire(&pool, &root, &repo, interrupted.id).await?;
    assert_eq!(owner.get(path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(owner.get(&download).await.status, StatusCode::NOT_FOUND);
    let bytes = response.into_body().collect().await?.to_bytes();
    inspect(&bytes, owner.token)?;
    preview_upload(&owner, &root, &bytes).await?;
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

async fn preview_upload(
    owner: &Client<'_>,
    root: &std::path::Path,
    bytes: &[u8],
) -> Result<(), BoxError> {
    let before = owner.get("/api/v1/changes").await.body;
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

async fn run_export(
    pool: DbPool,
    storage: Arc<LocalAttachments>,
    owner: &Client<'_>,
    path: &str,
) -> Result<(), BoxError> {
    let auth = RsAuth::builder()
        .ports(Fakes::new().ports())
        .config(
            AuthConfig::builder()
                .opaque_setup(Fakes::SETUP)
                .setup_token("test-only-setup-token")
                .build()?,
        )
        .build()
        .await?;
    let (_stop, shutdown) = tokio::sync::watch::channel(false);
    let runner = Runner::start(pool, auth.service().clone(), Some(storage), shutdown);
    timeout(Duration::from_secs(8), async {
        loop {
            if owner.get(path).await.body["data"]["status"] == "ready" {
                break;
            }
            sleep(Duration::from_millis(30)).await;
        }
    })
    .await?;
    runner.stop().await;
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
    migrate::run(&pool).await?;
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
