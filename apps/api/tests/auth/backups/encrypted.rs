use std::io::Write;

use age::scrypt::Recipient;
use age::secrecy::SecretString;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use milestones_core::BoxError;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::attachments::downloaded;
use crate::backups::{AUDIT, IMAGE, PASSPHRASE, merge};
use crate::encrypted::{ask, code, create, line, start, titles};
use crate::resources::{Client, FIRST, raw_sessions_with_storage};
use crate::{Reply, request, send};

const MERGE: &str = "/api/v1/backups/merge/encrypted";
const PATH: &str = "/api/v1/backups/preview/encrypted";

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn protected_device_backup_transfers_attachments_and_keeps_external_taskies_ids(
    pool: DbPool,
) -> Result<(), BoxError> {
    use milestones_client::BackupChoice;

    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 1024))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    let project = create(&source, "/api/v1/projects", json!({"title":"Seedlings"})).await;
    let tasks = format!("/api/v1/projects/{project}/tasks");
    ask(&source, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let source_task = ask(&source, "GET", &tasks, "", Value::Null).await;
    let source_id = source_task["items"][0]["id"].as_str().expect("task");
    let path = format!("{tasks}/{source_id}");
    let link = json!({"app":"taskies","server":"https://taskies.example","id":"external-task-id"});
    ask(&source, "POST", &format!("{path}/links"), "1", link.clone()).await;
    let upload = source
        .upload(
            &format!("{path}/attachments"),
            "photo.png",
            "image/png",
            IMAGE,
        )
        .await;
    assert_eq!(upload.status, StatusCode::CREATED.as_u16());
    let scope = BackupChoice {
        projects: None,
        include_attachments: true,
    };
    let original = source.back_up(&scope, None).await.expect("archive");
    let password = Some(PASSPHRASE.to_owned());
    let _encryption = super::ENCRYPTION_FIXTURE.lock().await;
    let protected = source
        .back_up(&scope, password.clone())
        .await
        .expect("protected archive");
    assert!(!crate::sealed::has(&protected, "Seedlings"));
    let same = source
        .preview_backup(protected.clone(), password.clone())
        .await
        .expect("preview");
    assert!(same.transfer_token.is_none());
    assert_eq!(
        code(
            source
                .restore_backup(protected.clone(), password.clone(), None)
                .await
        ),
        "BACKUP_CONFLICT"
    );

    // Exercise the file validation boundary with a standard age envelope, unseen by the server.
    let low_cost = fixture(&original)?;
    for (bytes, password, expected) in [
        (
            low_cost.clone(),
            Some("wrong-private-value".to_owned()),
            "BACKUP_DECRYPTION_FAILED",
        ),
        (low_cost.clone(), None, "INVALID_ARCHIVE"),
        (
            fixture(b"Private invalid ZIP data")?,
            password.clone(),
            "INVALID_ARCHIVE",
        ),
    ] {
        let refused = destination
            .restore_backup(bytes, password, None)
            .await
            .expect_err("rejected");
        assert_eq!(refused.code(), expected);
        let message = refused.message().await;
        for private in [
            "wrong-private-value",
            PASSPHRASE,
            "Private invalid ZIP data",
        ] {
            assert!(!message.contains(private));
        }
    }
    assert_eq!(
        titles(&destination, "/api/v1/projects").await,
        Vec::<String>::new()
    );
    let preview = destination
        .preview_backup(protected.clone(), password.clone())
        .await
        .expect("preview");
    let token = preview.transfer_token.expect("transfer confirmed");
    let restored = destination
        .transfer_backup(protected, password, token)
        .await
        .expect("transferred");
    assert_eq!(
        (restored.projects, restored.tasks, restored.attachments),
        (1, 1, 1)
    );

    let projects = ask(&destination, "GET", "/api/v1/projects", "", Value::Null).await;
    let added = projects["items"][0]["id"].as_str().expect("project");
    assert_ne!(added, project);
    let tasks = format!("/api/v1/projects/{added}/tasks");
    let records = ask(&destination, "GET", &tasks, "", Value::Null).await;
    let task = &records["items"][0];
    assert_eq!(task["title"], "Plant");
    assert_ne!(task["id"], source_id);
    let path = format!("{tasks}/{}", task["id"].as_str().expect("task"));
    let links = ask(
        &destination,
        "GET",
        &format!("{path}/links"),
        "",
        Value::Null,
    )
    .await;
    assert_eq!(links["items"], json!([link]));
    let collection = format!("{path}/attachments");
    let files = ask(&destination, "GET", &collection, "", Value::Null).await;
    let attachment = files["items"][0]["id"].as_str().expect("attachment");
    let restored = destination
        .download(&format!("{collection}/{attachment}"))
        .await
        .expect("file");
    assert_eq!(
        (restored.file_name.as_str(), restored.bytes.as_slice()),
        ("photo.png", IMAGE)
    );
    assert!(destination.assistant_projects().is_empty());
    let untouched = source
        .back_up(&scope, None)
        .await
        .expect("original unchanged");
    assert_eq!(
        super::replace::rows(&untouched)?,
        super::replace::rows(&original)?
    );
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
