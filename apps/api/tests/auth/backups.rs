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
use crate::tasks::{SECOND, create_item, project};
use crate::{PASSWORD, data, request, send, unauthorized};

const PATH: &str = "/api/v1/backups";
const IMAGE: &[u8] = b"raw\0image\xff";

pub async fn anonymous(router: &Router, openapi: &Value) {
    for (method, suffix) in [
        ("post", ""),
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
    let photo = upload(owner, &format!("{task}/attachments"), "photo.png", IMAGE).await;
    assert_eq!(photo.status, StatusCode::CREATED);
}

fn inspect(bytes: &[u8], token: &str) -> Result<(), BoxError> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(zip.len(), 3);
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    assert_eq!(manifest["format"], "milestones-backup");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["counts"]["projects"], 1);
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
        format!("{:x}", Sha256::digest(text.as_bytes()))
    );
    assert_eq!(manifest["data"]["size"], text.len());
    let data: Value = serde_json::from_str(&text)?;
    assert_eq!(data["tasks"][0]["title"], "Seedlings");
    assert_eq!(data["fields"][0]["title"], "Cost");
    assert_eq!(data["fieldValues"][0]["numberValue"], 2.5);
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
    assert_eq!(photo["sha256"], format!("{:x}", Sha256::digest(IMAGE)));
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
    tokio::fs::remove_dir_all(root).await?;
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
