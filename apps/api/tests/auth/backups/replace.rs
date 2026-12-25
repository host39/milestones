use std::io::Cursor;
use std::sync::Arc;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, IF_MATCH};
use milestones_api::LocalAttachments;
use milestones_core::BoxError;
use milestones_database::{DbPool, operations::migrate};
use serde_json::{Value, json};
use uuid::Uuid;
use zip::ZipArchive;

use crate::attachments::downloaded;
use crate::backups::merge::{export, fixture};
use crate::backups::{ENCRYPTION_FIXTURE, IMAGE, PASSPHRASE, encrypted, project_id};
use crate::resources::{Client, FIRST, sessions_with_storage};
use crate::tasks::{SECOND, THIRD};
use crate::{Reply, data, request, send};

pub(super) async fn submit(
    client: &Client<'_>,
    action: &str,
    bytes: &[u8],
    token: Option<&str>,
) -> Reply {
    let mime = if action.ends_with("/encrypted") {
        "multipart/form-data; boundary=preview"
    } else {
        "application/zip"
    };
    let mut upload = request("POST", &format!("/api/v1/backups/{action}"))
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .header(CONTENT_TYPE, mime);
    if let Some(token) = token {
        upload = upload.header(IF_MATCH, format!("\"REPLACE-{token}\""));
    }
    send(
        client.router,
        upload.body(Body::from(bytes.to_vec())).unwrap(),
    )
    .await
}

pub(super) async fn preview(client: &Client<'_>, bytes: &[u8]) -> String {
    let response = submit(client, "preview", bytes, None).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    data(&response.body, "replacementToken").to_owned()
}

pub(super) fn rows(bytes: &[u8]) -> Result<Value, BoxError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    Ok(serde_json::from_reader(archive.by_name("data.json")?)?)
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restoring_a_deleted_project_never_revives_legacy_grants(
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
    let former = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let project = crate::tasks::project(&owner).await;
    crate::sharing::join(&owner, &former, &project, "root", "editor").await;
    let archive = export(&pool, &storage, &owner, json!({})).await?;
    let removed = owner
        .write("DELETE", &project, Some(FIRST), Value::Null)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    crate::sharing::stale_member(&pool, &project, &admin).await;
    let additive = crate::backups::merge::merge(&owner, &archive).await;
    assert_eq!(additive.status, StatusCode::CONFLICT);
    assert_eq!(former.get(&project).await.status, StatusCode::NOT_FOUND);
    let token = preview(&owner, &archive).await;
    let replaced = submit(&owner, "replace", &archive, Some(&token)).await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.body);
    assert_eq!(owner.get(&project).await.status, StatusCode::OK);
    assert_eq!(former.get(&project).await.status, StatusCode::NOT_FOUND);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn replace_requires_current_full_preview_and_rolls_back_files(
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
    let other_project = crate::tasks::project(&other).await;
    let other_before = other.get("/api/v1/changes").await.body;
    let actor = Uuid::parse_str(user["data"]["user"]["id"].as_str().unwrap())?;
    let path = fixture(&pool, &owner).await;
    let project = path.split_once("/tasks/").unwrap().0;
    let attachment = Uuid::parse_str(path.rsplit('/').next().unwrap())?;
    let original = root.join(format!("{actor}.{attachment}"));
    let archive = export(&pool, &storage, &owner, json!({})).await?;
    let stale = preview(&owner, &archive).await;
    assert_eq!(
        submit(&owner, "replace", &archive, None).await.status,
        StatusCode::BAD_REQUEST
    );
    for options in [
        json!({"includeAttachments":false}),
        json!({"projectIds":[project_id(project)]}),
    ] {
        let partial = export(&pool, &storage, &owner, options).await?;
        let response = submit(&owner, "preview", &partial, None).await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.body);
        assert!(response.body["data"].get("replacementToken").is_none());
        let rejected = submit(&owner, "replace", &partial, Some(&stale)).await;
        assert_eq!(rejected.body["code"], "FULL_BACKUP_REQUIRED");
    }
    let discard = crate::tasks::project(&owner).await;
    let before = owner.get("/api/v1/changes").await.body;
    assert_eq!(
        submit(&owner, "replace", &archive, Some(&stale))
            .await
            .status,
        StatusCode::CONFLICT
    );
    let token = preview(&owner, &archive).await;
    // Even a new preview by another account cannot steal the archive's IDs.
    for confirmation in [token.clone(), preview(&other, &archive).await] {
        let denied = submit(&other, "replace", &archive, Some(&confirmation)).await;
        assert_eq!(denied.status, StatusCode::CONFLICT);
        assert_eq!(other.get("/api/v1/changes").await.body, other_before);
        assert_eq!(other.get(&other_project).await.status, StatusCode::OK);
    }
    // The change-feed trigger fires at COMMIT after file sync. Rollback must
    // preserve old bytes, metadata, history and the preview's cursor.
    sqlx::query("ALTER TABLE record_changes ADD CONSTRAINT reject_restore CHECK (false) NOT VALID")
        .execute(&pool)
        .await?;
    let failed = submit(&owner, "replace", &archive, Some(&token)).await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    sqlx::query("ALTER TABLE record_changes DROP CONSTRAINT reject_restore")
        .execute(&pool)
        .await?;
    storage.reconcile().await?;
    assert_eq!(owner.get(&discard).await.status, StatusCode::OK);
    assert_eq!(owner.get("/api/v1/changes").await.body, before);
    assert_eq!(tokio::fs::read(&original).await?, IMAGE);
    downloaded(&owner, &path, IMAGE, FIRST, "photo%2Epng").await;
    let restored = submit(&owner, "replace", &archive, Some(&token)).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(owner.get(&discard).await.status, StatusCode::NOT_FOUND);
    assert_ne!(owner.get("/api/v1/changes").await.body, before);
    assert_eq!(
        submit(&owner, "replace", &archive, Some(&token))
            .await
            .status,
        StatusCode::CONFLICT
    );
    let current: Uuid =
        sqlx::query_scalar("SELECT file_id FROM attachments WHERE owner_id=$1 AND id=$2")
            .bind(actor)
            .bind(attachment)
            .fetch_one(&pool)
            .await?;
    assert_ne!(current, attachment);
    storage.reconcile().await?;
    assert!(!original.exists());
    assert_eq!(
        tokio::fs::read(root.join(format!("{actor}.{current}"))).await?,
        IMAGE
    );
    downloaded(&owner, &path, IMAGE, SECOND, "photo%2Epng").await;
    assert_eq!(
        owner
            .write("DELETE", &path, Some(FIRST), Value::Null)
            .await
            .status,
        StatusCode::PRECONDITION_FAILED
    );
    let round_trip = export(&pool, &storage, &owner, json!({})).await?;
    assert_eq!(rows(&round_trip)?, rows(&archive)?);
    let _slot = ENCRYPTION_FIXTURE.lock().await;
    let age = encrypted::fixture(&round_trip)?;
    let form = encrypted::form(&age, PASSPHRASE);
    let checked = submit(&owner, "preview/encrypted", &form, None).await;
    assert_eq!(checked.status, StatusCode::OK, "{}", checked.body);
    let token = data(&checked.body, "replacementToken");
    let wrong = encrypted::form(&age, "wrong");
    let rejected = submit(&owner, "replace/encrypted", &wrong, Some(token)).await;
    assert_eq!(rejected.body["code"], "BACKUP_DECRYPTION_FAILED");
    downloaded(&owner, &path, IMAGE, SECOND, "photo%2Epng").await;
    let encrypted = submit(&owner, "replace/encrypted", &form, Some(token)).await;
    assert_eq!(encrypted.status, StatusCode::OK, "{}", encrypted.body);
    storage.reconcile().await?;
    downloaded(&owner, &path, IMAGE, THIRD, "photo%2Epng").await;
    assert_eq!(other.get("/api/v1/changes").await.body, other_before);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}
