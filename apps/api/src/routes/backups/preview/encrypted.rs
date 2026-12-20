//! The encrypted upload and its authenticated plaintext both use scratch
//! files unlinked before any data is written. No filename is trusted.
use std::fs::File;
use std::io::{BufReader, Read, Seek, Write};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};

use age::Decryptor;
use age::scrypt::Identity;
use age::secrecy::SecretString;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::{Extension, Json};
use futures_util::{Stream, StreamExt, stream};
use milestones_contracts::{
    BackupPreviewDto, DetailsResponse, ErrorResponse, backup::EncryptedBackupUpload,
};
use milestones_core::DomainError;
use milestones_middleware::{Caller, HttpError};
use multer::{Constraints, Error, Multipart, SizeLimit};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::backup::{MAX_BYTES, PreviewError};
use crate::config::AppState;
use crate::routes::backups::{exporter, preview, protected};
use crate::storage::backups::Exporter;

// Allow for the age header, nonce and authentication tags on 64 KiB chunks.
const CIPHERTEXT: u64 = MAX_BYTES + 1024 * 1024;
const OVERHEAD: u64 = 64 * 1024;
const FRAME: usize = 32 * 1024;

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(encrypted))
        .routes(routes!(merge))
        .routes(routes!(replace))
}

fn invalid_form() -> HttpError {
    DomainError::validation("Send exactly one file and one UTF-8 password.").into()
}

fn large() -> HttpError {
    preview::invalid(PreviewError::Limit)
}

fn multipart_error(error: Error) -> HttpError {
    match error {
        Error::NoMultipart | Error::DecodeContentType(_) => HttpError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: "UNSUPPORTED_MEDIA_TYPE",
            message: "Use multipart/form-data.",
        },
        Error::FieldSizeExceeded { .. } | Error::StreamSizeExceeded { .. } => large(),
        Error::StreamReadFailed(inner)
            if matches!(
                inner.downcast_ref::<Error>(),
                Some(Error::StreamSizeExceeded { .. })
            ) =>
        {
            large()
        }
        _ => invalid_form(),
    }
}

// Multer polls its source until Pending, including before finding a field.
// Count *all* bytes not yet written as file data to bound its read-ahead,
// preamble and headers even if a boundary never arrives.
fn frames(
    body: Body,
    buffered: &AtomicU64,
) -> impl Stream<Item = Result<Bytes, Error>> + Send + '_ {
    stream::try_unfold(
        (body.into_data_stream(), Bytes::new()),
        move |(mut input, mut pending)| async move {
            tokio::task::yield_now().await;
            while pending.is_empty() {
                let Some(frame) = input.next().await else {
                    return Ok(None);
                };
                pending = frame.map_err(|_| Error::IncompleteStream)?;
                if pending.is_empty() {
                    tokio::task::yield_now().await;
                }
            }
            let chunk = pending.split_to(pending.len().min(FRAME));
            let size = chunk.len() as u64;
            let limit = OVERHEAD + 8 * FRAME as u64;
            if buffered.fetch_add(size, Ordering::Relaxed) + size > limit {
                return Err(Error::StreamSizeExceeded { limit });
            }
            Ok(Some((chunk, (input, pending))))
        },
    )
}

async fn fields(
    form: &mut Multipart<'_>,
    file: &mut tokio::fs::File,
    buffered: &AtomicU64,
) -> Result<SecretString, HttpError> {
    let mut password = None;
    let mut found = false;
    while let Some(mut field) = form.next_field().await.map_err(multipart_error)? {
        match field.name() {
            Some("password") if password.is_none() && field.file_name().is_none() => {
                let raw = field.bytes().await.map_err(multipart_error)?;
                let value = String::from_utf8(raw.to_vec()).map_err(|_| invalid_form())?;
                password = Some(protected::password(value)?);
            }
            Some("file") if !found => {
                found = true;
                while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                    file.write_all(&chunk).await.map_err(preview::write_error)?;
                    buffered.fetch_sub(chunk.len() as u64, Ordering::Relaxed);
                }
            }
            _ => return Err(invalid_form()),
        }
    }
    if !found {
        return Err(invalid_form());
    }
    password.ok_or_else(invalid_form)
}

async fn receive(exporter: &Exporter, request: Request) -> Result<(File, SecretString), HttpError> {
    let headers = request.headers();
    if headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|n| n > CIPHERTEXT + OVERHEAD)
    {
        return Err(large());
    }
    let mime = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let boundary = multer::parse_boundary(mime).map_err(multipart_error)?;
    if !(1..=70).contains(&boundary.len()) {
        return Err(invalid_form());
    }
    let limits = SizeLimit::new()
        .whole_stream(CIPHERTEXT + OVERHEAD)
        .per_field(CIPHERTEXT)
        .for_field("password", 4096);
    let constraints = Constraints::new()
        .allowed_fields(vec!["file", "password"])
        .size_limit(limits);
    let (mut file, reader) = exporter.scratch().await?;
    let buffered = AtomicU64::new(0);
    let mut input = std::pin::pin!(frames(request.into_body(), &buffered));
    let mut form = Multipart::with_constraints(input.by_ref(), boundary, constraints);
    let password = fields(&mut form, &mut file, &buffered).await?;
    drop(form);
    // A final boundary can precede the last HTTP frame.
    while let Some(chunk) = input.next().await {
        chunk.map_err(multipart_error)?;
    }
    if buffered.load(Ordering::Relaxed) > OVERHEAD {
        return Err(large());
    }
    file.flush().await.map_err(preview::write_error)?;
    Ok((reader, password))
}

fn unreadable() -> HttpError {
    HttpError::Status {
        status: StatusCode::BAD_REQUEST,
        code: "BACKUP_DECRYPTION_FAILED",
        message: "The password is incorrect or the encrypted backup is damaged.",
    }
}

fn decrypt(
    mut file: File,
    password: SecretString,
    mut writer: File,
    stop: &oneshot::Sender<()>,
) -> Result<(), HttpError> {
    // age reads a header line at a time. Check the complete header and nonce
    // through a bounded reader first, then rewind this private immutable file.
    let header = Decryptor::new_buffered(BufReader::new((&mut file).take(8192)))
        .map_err(|_| unreadable())?;
    if !header.is_scrypt() || stop.is_closed() {
        return Err(unreadable());
    }
    drop(header);
    file.rewind().map_err(preview::write_error)?;
    let decryptor = Decryptor::new_buffered(BufReader::new(file)).map_err(|_| unreadable())?;
    let mut identity = Identity::new(password);
    identity.set_max_work_factor(protected::WORK_FACTOR);
    let mut plain = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|_| unreadable())?;
    drop(identity);
    let mut remaining = MAX_BYTES;
    let mut buffer = [0; 64 * 1024];
    loop {
        if stop.is_closed() {
            return Err(unreadable());
        }
        let count = plain.read(&mut buffer).map_err(|_| unreadable())?;
        if count == 0 {
            return Ok(());
        }
        remaining = remaining.checked_sub(count as u64).ok_or_else(large)?;
        writer
            .write_all(&buffer[..count])
            .map_err(preview::write_error)?;
    }
}

/// Validate a binary age passphrase backup for restore. Nothing is imported.
/// Send one password and one file. Accepts scrypt work factors up to 18.
#[utoipa::path(
    post, path = "/api/v1/backups/preview/encrypted", tag = "backups", operation_id = "previewEncryptedBackup",
    security(("bearerAuth" = [])),
    request_body(content = EncryptedBackupUpload, content_type = "multipart/form-data"),
    responses(
        (status = 200, description = "Verified archive counts", body = DetailsResponse<BackupPreviewDto>),
        (status = 400, description = "Invalid upload, password or archive", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 408, description = "Upload timeout", body = ErrorResponse),
        (status = 413, description = "Backup exceeds preview limits", body = ErrorResponse),
        (status = 415, description = "Expected multipart/form-data", body = ErrorResponse),
        (status = 422, description = "Unsupported backup content", body = ErrorResponse),
        (status = 429, description = "Backup processing busy", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn encrypted(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
    request: Request,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let exporter = exporter(&state, query)?;
    let input = authenticated(exporter, request).await?;
    preview::preflight(input, caller.user_id, &state).await
}

/// Add a binary age passphrase backup without replacing existing records.
/// Uses the same limits and validation as plaintext merge. Send one password
/// and one file. The entire age stream must authenticate before staging starts.
#[utoipa::path(
    post, path = "/api/v1/backups/merge/encrypted", tag = "backups", operation_id = "mergeEncryptedBackup",
    security(("bearerAuth" = [])),
    request_body(content = EncryptedBackupUpload, content_type = "multipart/form-data"),
    responses(
        (status = 200, description = "Committed archive counts", body = DetailsResponse<BackupPreviewDto>),
        (status = 400, description = "Invalid upload, password or archive", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 408, description = "Upload timeout", body = ErrorResponse),
        (status = 409, description = "Overlapping record identities", body = ErrorResponse),
        (status = 413, description = "Merge exceeds size limits", body = ErrorResponse),
        (status = 415, description = "Expected multipart/form-data", body = ErrorResponse),
        (status = 422, description = "Unsupported backup content or attachment storage limit exceeded", body = ErrorResponse),
        (status = 429, description = "Backup processing busy", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn merge(
    State(state): State<AppState>,
    caller: Caller,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let exporter = exporter(&state, query)?;
    let input = authenticated(exporter, request).await?;
    preview::apply(exporter, &state, caller, peer, input, None).await
}

/// Replace the caller's planning workspace with a full account backup including files.
/// Preview first. Confirm the destination and type REPLACE before submitting the
/// quoted If-Match value "REPLACE-<replacementToken>". A new edit requires a new preview.
/// Account credentials remain unchanged. Sharing grants and progress samples are cleared.
#[utoipa::path(
    post, path = "/api/v1/backups/replace/encrypted", tag = "backups", operation_id = "replaceEncryptedBackup",
    security(("bearerAuth" = [])),
    params(("If-Match" = String, Header, description = "Quoted REPLACE- token returned by preview")),
    request_body(content = EncryptedBackupUpload, content_type = "multipart/form-data"),
    responses(
        (status = 200, description = "Committed archive counts", body = DetailsResponse<BackupPreviewDto>),
        (status = 400, description = "Invalid upload, password or archive", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 408, description = "Upload timeout", body = ErrorResponse),
        (status = 409, description = "Stale preview or conflicting record IDs", body = ErrorResponse),
        (status = 413, description = "Restore exceeds size limits", body = ErrorResponse),
        (status = 415, description = "Expected multipart/form-data", body = ErrorResponse),
        (status = 422, description = "Unsupported backup content or attachment storage limit exceeded", body = ErrorResponse),
        (status = 429, description = "Backup processing busy", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Storage disabled", body = ErrorResponse)
    )
)]
async fn replace(
    State(state): State<AppState>,
    caller: Caller,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Result<Json<DetailsResponse<BackupPreviewDto>>, HttpError> {
    let exporter = exporter(&state, query)?;
    let confirmation = preview::confirmation(&request)?;
    let input = authenticated(exporter, request).await?;
    preview::apply(exporter, &state, caller, peer, input, Some(confirmation)).await
}

async fn authenticated(
    exporter: &Exporter,
    request: Request,
) -> Result<preview::Upload, HttpError> {
    let permit = preview::acquire(exporter)?;
    let (file, password) = preview::upload(receive(exporter, request)).await?;
    let crypto_slot = protected::acquire()?;
    let (writer, reader) = exporter.scratch().await?;
    let writer = writer.into_std().await;
    let (stop, _connected) = oneshot::channel::<()>();
    tokio::task::spawn_blocking(move || {
        // Cancellation cannot release either slot while decryption is running.
        let _crypto_slot = crypto_slot;
        decrypt(file, password, writer, &stop)?;
        // Only authenticated EOF can transfer the reader and upload slot to
        // validation. The encrypted scratch file and KDF slot drop here.
        Ok(preview::Upload {
            file: reader,
            permit,
        })
    })
    .await
    .map_err(|_| {
        DomainError::internal(
            "api.backups.decrypt.worker.failed",
            "Backup decryption failed",
        )
    })?
}
