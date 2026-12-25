use std::io::Write;
use std::sync::Arc;

use age::scrypt::Recipient;
use age::secrecy::SecretString;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use http_body_util::BodyExt;
use milestones_api::LocalAttachments;
use milestones_core::BoxError;
use milestones_database::DbPool;
use milestones_database::operations::migrate;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::attachments::downloaded;
use crate::backups::{AUDIT, IMAGE, PASSPHRASE, merge};
use crate::resources::{Client, FIRST, sessions_with_storage};
use crate::{Reply, data, request, send};

const MERGE: &str = "/api/v1/backups/merge/encrypted";
const PATH: &str = "/api/v1/backups/preview/encrypted";

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn published_protected_download_restores_into_an_empty_account(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = tempfile::tempdir()?;
    let storage = Arc::new(LocalAttachments::open(&root.path().join("files"), pool.clone()).await?);
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let destination = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    super::fixture(&source).await;
    assert_eq!(
        destination.get("/api/v1/projects").await.body,
        json!({"items":[],"total":0})
    );
    let queued = source.write("POST", super::PATH, None, json!({})).await;
    assert_eq!(queued.status, StatusCode::ACCEPTED);
    let path = queued.headers[LOCATION].to_str()?;
    super::run_export(pool, storage, &source, path).await?;
    let download = format!("{path}/download");
    let ready_zip = || async {
        let req = request("GET", &download)
            .header(AUTHORIZATION, format!("Bearer {}", source.token))
            .body(Body::empty())?;
        let response = router.clone().oneshot(req).await?;
        assert_eq!(response.status(), StatusCode::OK);
        Ok::<_, BoxError>(response.into_body().collect().await?.to_bytes())
    };
    let original = ready_zip().await?;
    let _encryption = super::ENCRYPTION_FIXTURE.lock().await;
    let req = request("POST", &download)
        .header(AUTHORIZATION, format!("Bearer {}", source.token))
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"password": PASSPHRASE}).to_string()))?;
    let response = router.clone().oneshot(req).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let protected = response.into_body().collect().await?.to_bytes();
    let transfer = format!("{MERGE}?reassign=foreign");
    let rejected = upload(&source, &transfer, form(&protected, PASSPHRASE)).await;
    assert_eq!(rejected.status, StatusCode::CONFLICT, "{}", rejected.body);
    assert_eq!(rejected.body["code"], "BACKUP_CONFLICT");
    assert_eq!(ready_zip().await?, original);

    let restored = upload(&destination, &transfer, form(&protected, PASSPHRASE)).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    for field in ["projects", "tasks", "attachments"] {
        assert_eq!(restored.body["data"][field], 1);
    }
    let projects = destination.get("/api/v1/projects").await;
    let project = projects.body["items"][0]["id"].as_str().expect("project");
    let tasks = destination
        .get(&format!("/api/v1/projects/{project}/tasks"))
        .await;
    assert_eq!(tasks.body["items"][0]["title"], "Seedlings");
    let task = tasks.body["items"][0]["id"].as_str().expect("task");
    let collection = format!("/api/v1/projects/{project}/tasks/{task}/attachments");
    let attachments = destination.get(&collection).await;
    let attachment = attachments.body["items"][0]["id"].as_str().expect("file");
    let path = format!("{collection}/{attachment}");
    downloaded(&destination, &path, IMAGE, FIRST, "photo%2Epng").await;
    Ok(())
}

pub(super) fn form(bytes: &[u8], password: &str) -> Vec<u8> {
    let mut data = format!(
        "--preview\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n{password}\r\n\
         --preview\r\nContent-Disposition: form-data; name=\"file\"; filename=\"private.zip.age\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n"
    ).into_bytes();
    data.extend_from_slice(bytes);
    data.extend_from_slice(b"\r\n--preview--\r\n");
    data
}

async fn upload(owner: &Client<'_>, path: &str, bytes: Vec<u8>) -> Reply {
    let frames = bytes
        .chunks(131)
        .map(|part| Ok::<_, std::io::Error>(part.to_vec()))
        .collect::<Vec<_>>();
    let req = request("POST", path)
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header(CONTENT_TYPE, "multipart/form-data; boundary=preview")
        .header("x-forwarded-for", "203.0.113.17")
        .body(Body::from_stream(futures_util::stream::iter(frames)))
        .unwrap();
    send(owner.router, req).await
}

pub(super) async fn disabled(owner: &Client<'_>) {
    for path in [PATH, MERGE] {
        let result = upload(owner, path, form(b"pending", PASSPHRASE)).await;
        assert_eq!(result.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(result.body["code"], "BACKUPS_UNAVAILABLE");
    }
}

pub(super) async fn while_downloading(owner: &Client<'_>) {
    for path in [PATH, MERGE] {
        let result = upload(owner, path, form(b"pending", PASSPHRASE)).await;
        // The slow download has released the key derivation slot. Even an
        // invalid envelope now reaches the decryptor and gets a normal error.
        assert_eq!(result.status, StatusCode::BAD_REQUEST);
        assert_eq!(result.body["code"], "BACKUP_DECRYPTION_FAILED");
    }
}

// A second standard age fixture at low test-only cost covers both rejected
// paths without repeating production scrypt for each negative assertion.
pub(super) fn fixture(zip: &[u8]) -> Result<Vec<u8>, BoxError> {
    let mut recipient = Recipient::new(SecretString::from(PASSPHRASE.to_owned()));
    recipient.set_work_factor(10);
    let encryptor =
        age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))?;
    let mut writer = encryptor.wrap_output(Vec::new())?;
    writer.write_all(zip)?;
    Ok(writer.finish()?)
}

pub(super) async fn preview(owner: &Client<'_>, age: &[u8], zip: &[u8]) -> Result<(), BoxError> {
    let before = owner.get("/api/v1/changes").await.body;
    let valid = upload(owner, PATH, form(age, PASSPHRASE)).await;
    assert_eq!(valid.status, StatusCode::OK, "{}", valid.body);
    assert_eq!(valid.headers[CACHE_CONTROL], "private, no-store");
    for field in ["projects", "tasks", "attachments"] {
        assert_eq!(valid.body["data"][field], 1);
    }
    // An age envelope cannot be applied through the plaintext merge route,
    // even if submitted with a ZIP content type.
    let rejected = merge::merge(owner, age).await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert_eq!(rejected.body["code"], "INVALID_ARCHIVE");
    reject_envelopes(owner, PATH, &fixture(zip)?).await;
    let mut duplicate = form(age, PASSPHRASE);
    duplicate.truncate(duplicate.len() - b"--preview--\r\n".len());
    duplicate.extend_from_slice(b"--preview\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nsecond\r\n--preview--\r\n");
    assert_eq!(
        upload(owner, PATH, duplicate).await.status,
        StatusCode::BAD_REQUEST
    );
    let wrong_type = owner.write("POST", PATH, None, json!({})).await;
    assert_eq!(wrong_type.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        upload(owner, PATH, form(age, "")).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        upload(owner, PATH, form(age, &"a".repeat(4097)))
            .await
            .status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        upload(owner, PATH, vec![b'x'; 512 * 1024]).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(owner.get("/api/v1/changes").await.body, before);
    Ok(())
}

async fn reject_envelopes(owner: &Client<'_>, path: &str, age: &[u8]) {
    let mut other = age.to_vec();
    let wrong = upload(owner, path, form(&other, "wrong-private-value")).await;
    *other.last_mut().unwrap() ^= 1;
    let damaged = upload(owner, path, form(&other, PASSPHRASE)).await;
    other.pop();
    let truncated = upload(owner, path, form(&other, PASSPHRASE)).await;
    for response in [wrong, damaged, truncated] {
        assert_eq!(response.status, StatusCode::BAD_REQUEST);
        assert_eq!(response.body["code"], "BACKUP_DECRYPTION_FAILED");
        for private in [
            PASSPHRASE,
            "wrong-private-value",
            "private.zip.age",
            "Seedlings",
        ] {
            assert!(!response.body.to_string().contains(private));
        }
    }
}

async fn reject_invalid_restore(
    owner: &Client<'_>,
    age: &[u8],
    path: &str,
    before: &Value,
) -> Result<(), BoxError> {
    reject_envelopes(owner, MERGE, age).await;
    let invalid = fixture(b"private invalid zip")?;
    let rejected = upload(owner, MERGE, form(&invalid, PASSPHRASE)).await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert_eq!(rejected.body["code"], "INVALID_ARCHIVE");
    assert!(!rejected.body.to_string().contains("private invalid zip"));
    assert_eq!(owner.get(path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(&owner.get("/api/v1/changes").await.body, before);
    Ok(())
}

// Reuse the download test's process-wide KDF slot sequentially. Remap only the
// synthetic fixture's identities to represent a separate installation.
pub(super) async fn restore(
    owner: &Client<'_>,
    zip: &[u8],
    actor: &Value,
    prior_actor: &Value,
) -> Result<(), BoxError> {
    let (independent, rows) = merge::independent(zip, |_| {})?;
    let age = fixture(&independent)?;
    let attachment = &rows["attachments"][0];
    let path = format!(
        "/api/v1/projects/{}/tasks/{}/attachments/{}",
        attachment["projectId"].as_str().unwrap(),
        attachment["workId"].as_str().unwrap(),
        attachment["id"].as_str().unwrap(),
    );
    let audit = format!("{AUDIT}?eventType=backup.restore");
    let prior_audit = owner.get(&audit).await.body;
    merge::assert_restore_events(&prior_audit, &[(prior_actor, "failed")]);
    let before = owner.get("/api/v1/changes").await.body;
    let anonymous = request("POST", MERGE)
        .header(CONTENT_TYPE, "multipart/form-data; boundary=preview")
        .body(Body::from(form(&age, PASSPHRASE)))?;
    assert_eq!(
        send(owner.router, anonymous).await.status,
        StatusCode::UNAUTHORIZED
    );
    reject_invalid_restore(owner, &age, &path, &before).await?;
    assert_eq!(owner.get(&audit).await.body, prior_audit);

    let applied = upload(owner, MERGE, form(&age, PASSPHRASE)).await;
    assert_eq!(applied.status, StatusCode::OK, "{}", applied.body);
    assert_eq!(applied.headers[CACHE_CONTROL], "private, no-store");
    for field in ["projects", "tasks", "attachments"] {
        assert_eq!(applied.body["data"][field], 1);
    }
    let after = owner.get("/api/v1/changes").await.body;
    assert_ne!(after, before);
    downloaded(owner, &path, IMAGE, FIRST, "photo%2Epng").await;
    let duplicate = upload(owner, MERGE, form(&age, PASSPHRASE)).await;
    assert_eq!(duplicate.status, StatusCode::CONFLICT);
    assert_eq!(duplicate.body["code"], "BACKUP_CONFLICT");
    assert_eq!(owner.get("/api/v1/changes").await.body, after);
    let events = owner.get(&audit).await.body;
    merge::assert_restore_events(
        &events,
        &[
            (actor, "failed"),
            (actor, "succeeded"),
            (prior_actor, "failed"),
        ],
    );
    assert!(!events.to_string().contains(PASSPHRASE));
    Ok(())
}

pub(super) async fn merge_zip(owner: &Client<'_>, zip: &[u8]) -> Result<Reply, BoxError> {
    Ok(upload(owner, MERGE, form(&fixture(zip)?, PASSPHRASE)).await)
}

pub(super) async fn transfer_zip(owner: &Client<'_>, zip: &[u8]) -> Result<Reply, BoxError> {
    let path = format!("{MERGE}?reassign=foreign");
    Ok(upload(owner, &path, form(&fixture(zip)?, PASSPHRASE)).await)
}
