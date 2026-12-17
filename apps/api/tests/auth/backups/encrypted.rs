use std::io::Write;

use age::scrypt::Recipient;
use age::secrecy::SecretString;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use milestones_core::BoxError;
use serde_json::json;

use crate::backups::{PASSPHRASE, merge};
use crate::resources::Client;
use crate::{Reply, request, send};

const PATH: &str = "/api/v1/backups/preview/encrypted";

fn form(bytes: &[u8], password: &str) -> Vec<u8> {
    let mut data = format!(
        "--preview\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n{password}\r\n\
         --preview\r\nContent-Disposition: form-data; name=\"file\"; filename=\"private.zip.age\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n"
    ).into_bytes();
    data.extend_from_slice(bytes);
    data.extend_from_slice(b"\r\n--preview--\r\n");
    data
}

async fn upload(owner: &Client<'_>, bytes: Vec<u8>) -> Reply {
    let frames = bytes
        .chunks(131)
        .map(|part| Ok::<_, std::io::Error>(part.to_vec()))
        .collect::<Vec<_>>();
    let req = request("POST", PATH)
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header(CONTENT_TYPE, "multipart/form-data; boundary=preview")
        .body(Body::from_stream(futures_util::stream::iter(frames)))
        .unwrap();
    send(owner.router, req).await
}

pub(super) async fn disabled(owner: &Client<'_>) {
    let result = upload(owner, form(b"pending", PASSPHRASE)).await;
    assert_eq!(result.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(result.body["code"], "BACKUPS_UNAVAILABLE");
}

pub(super) async fn busy(owner: &Client<'_>) {
    let result = upload(owner, form(b"pending", PASSPHRASE)).await;
    assert_eq!(result.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(result.body["code"], "BACKUP_ENCRYPTION_BUSY");
}

// A second standard age fixture at low test-only cost covers both rejected
// paths without repeating production scrypt for each negative assertion.
fn fixture(zip: &[u8]) -> Result<Vec<u8>, BoxError> {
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
    let valid = upload(owner, form(age, PASSPHRASE)).await;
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
    let mut other = fixture(zip)?;
    let wrong = upload(owner, form(&other, "wrong-private-value")).await;
    other.pop();
    let damaged = upload(owner, form(&other, PASSPHRASE)).await;
    for response in [wrong, damaged] {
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
    let mut duplicate = form(age, PASSPHRASE);
    duplicate.truncate(duplicate.len() - b"--preview--\r\n".len());
    duplicate.extend_from_slice(b"--preview\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\nsecond\r\n--preview--\r\n");
    assert_eq!(
        upload(owner, duplicate).await.status,
        StatusCode::BAD_REQUEST
    );
    let wrong_type = owner.write("POST", PATH, None, json!({})).await;
    assert_eq!(wrong_type.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        upload(owner, form(age, "")).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        upload(owner, form(age, &"a".repeat(4097))).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        upload(owner, vec![b'x'; 512 * 1024]).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(owner.get("/api/v1/changes").await.body, before);
    Ok(())
}
