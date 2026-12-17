use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use futures_util::StreamExt;
use jiff::Timestamp;
use milestones_core::{Attachment, AttachmentFields, DomainError, WorkScope};
use milestones_database::repositories::ATTACHMENT_QUOTA_EXCEEDED;
use milestones_middleware::HttpError;
use multer::{Constraints, Error, Multipart, SizeLimit};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::attachments::{storage, validate_name};

const OVERHEAD: u64 = 64 * 1024;

fn invalid() -> HttpError {
    DomainError::validation("Send one file in the file field.")
        .with_field("file")
        .into()
}

fn large() -> HttpError {
    HttpError::Status {
        status: StatusCode::PAYLOAD_TOO_LARGE,
        message: "The upload exceeds the configured size limit.",
        code: "PAYLOAD_TOO_LARGE",
    }
}

fn multipart_error(error: Error) -> HttpError {
    match error {
        Error::FieldSizeExceeded { .. } | Error::StreamSizeExceeded { .. } => large(),
        Error::NoMultipart | Error::DecodeContentType(_) => HttpError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            message: "Use multipart/form-data.",
            code: "UNSUPPORTED_MEDIA_TYPE",
        },
        _ => invalid(),
    }
}

async fn copy_file(
    multipart: &mut Multipart<'_>,
    file: &mut File,
) -> Result<AttachmentFields, HttpError> {
    let mut field = multipart
        .next_field()
        .await
        .map_err(multipart_error)?
        .ok_or_else(invalid)?;
    let file_name = field.file_name().ok_or_else(invalid)?.to_owned();
    validate_name(&file_name)?;
    let media_type = field
        .content_type()
        .map_or("application/octet-stream", |mime| mime.essence_str())
        .to_owned();
    let mut byte_size = 0;
    while let Some(bytes) = field.chunk().await.map_err(multipart_error)? {
        file.write_all(&bytes)
            .await
            .map_err(|error| DomainError::internal("api.attachments.write.failed", error))?;
        byte_size += bytes.len() as u64;
    }
    drop(field);
    if multipart
        .next_field()
        .await
        .map_err(multipart_error)?
        .is_some()
    {
        return Err(invalid());
    }
    Ok(AttachmentFields {
        file_name,
        media_type,
        byte_size,
    })
}

async fn receive(
    request: Request,
    boundary: String,
    limit: u64,
    file: &mut File,
) -> Result<AttachmentFields, HttpError> {
    let constraints = Constraints::new().allowed_fields(vec!["file"]).size_limit(
        SizeLimit::new()
            .whole_stream(limit + OVERHEAD)
            .per_field(limit),
    );
    let mut frames = request.into_body().into_data_stream();
    let mut total = 0u64;
    let stream = frames.by_ref().inspect(|frame| {
        if let Ok(bytes) = frame {
            total += bytes.len() as u64;
        }
    });
    let mut multipart = Multipart::with_constraints(stream, boundary, constraints);
    let fields = copy_file(&mut multipart, file).await?;
    drop(multipart);
    // The parser can stop at the final boundary before the last HTTP frame.
    let mut remaining = (fields.byte_size + OVERHEAD)
        .checked_sub(total)
        .ok_or_else(large)?;
    while let Some(frame) = frames.next().await {
        let bytes = frame.map_err(|_| invalid())?;
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(large)?;
    }
    Ok(fields)
}

pub async fn upload(
    state: &AppState,
    owner: Uuid,
    scope: WorkScope,
    request: Request,
) -> Result<Attachment, HttpError> {
    let (storage, metadata) = storage(state)?;
    // Only this handler consumes a raw body. Multipart enforces both limits while
    // reading frames, independently of Content-Length or the shared JSON limit.
    let limit = state.config.attachment_max_bytes;
    let headers = request.headers();
    if headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|size| size > limit + OVERHEAD)
    {
        return Err(large());
    }
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let boundary = multer::parse_boundary(content_type).map_err(multipart_error)?;
    if boundary.is_empty() || boundary.len() > 70 {
        return Err(invalid());
    }
    // Reject a foreign or stale work path before allocating storage. The
    // repository verifies it again under the project lock at publication.
    state.work.get(owner, scope.parent, scope.item_id).await?;
    let (upload, mut file) = storage.begin(owner).await?;
    let fields = match receive(request, boundary, limit, &mut file).await {
        Ok(fields) => fields,
        Err(error) => {
            drop(file);
            upload.discard().await;
            return Err(error);
        }
    };
    upload.sync(file).await?;
    let item = match metadata
        .create(owner, scope, Some(upload.id), Timestamp::now(), fields)
        .await
    {
        Ok(item) => item,
        // Quota rejection precedes all metadata writes. Other errors can
        // include an uncertain COMMIT and must leave bytes for reconciliation.
        Err(error) if error.code() == ATTACHMENT_QUOTA_EXCEEDED => {
            upload.discard().await;
            return Err(error.into());
        }
        Err(error) => return Err(error.with_field("fileName").into()),
    };
    upload.publish().await?;
    Ok(item)
}
