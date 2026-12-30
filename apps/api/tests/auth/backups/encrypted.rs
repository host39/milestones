use std::io::Write;

use age::scrypt::Recipient;
use age::secrecy::SecretString;
use axum::http::StatusCode;
use milestones_client::Engine;
use milestones_core::BoxError;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::backups::{IMAGE, PASSPHRASE};
use crate::encrypted::{Line, ask, code, create, line, start, titles};
use crate::resources::raw_sessions_with_storage;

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

pub(super) async fn verify_password_input(
    owner: &Engine<Line>,
    plain: &[u8],
    protected: &[u8],
) -> Result<(), BoxError> {
    let password = Some(PASSPHRASE.to_owned());
    let preview = owner
        .preview_backup(protected.to_vec(), password.clone())
        .await
        .expect("encrypted backup preview");
    assert_eq!(
        (preview.projects, preview.tasks, preview.attachments),
        (1, 1, 1)
    );
    assert_eq!(
        code(owner.preview_backup(protected.to_vec(), None).await),
        "INVALID_ARCHIVE"
    );
    let sample = fixture(plain)?;
    let mut damaged = sample.clone();
    *damaged.last_mut().expect("nonempty fixture") ^= 1;
    let mut truncated = sample.clone();
    truncated.pop();
    for (bytes, password) in [
        (sample, Some("wrong-private-value".to_owned())),
        (damaged, password.clone()),
        (truncated, password.clone()),
    ] {
        let reply = owner.preview_backup(bytes.clone(), password.clone()).await;
        assert_eq!(code(reply), "BACKUP_DECRYPTION_FAILED");
        let reply = owner.restore_backup(bytes, password, None).await;
        assert_eq!(code(reply), "BACKUP_DECRYPTION_FAILED");
    }
    for password in [String::new(), "a".repeat(4097)] {
        assert_eq!(
            code(
                owner
                    .preview_backup(protected.to_vec(), Some(password))
                    .await
            ),
            "VALIDATION_ERROR"
        );
    }
    let invalid = fixture(b"private invalid zip")?;
    assert_eq!(
        code(owner.restore_backup(invalid, password, None).await),
        "INVALID_ARCHIVE"
    );
    Ok(())
}
