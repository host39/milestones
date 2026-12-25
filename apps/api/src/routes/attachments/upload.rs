mod chunks;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use jiff::Timestamp;
use milestones_core::{Access, AttachmentFields, AttachmentScope, DomainError};
use milestones_database::repositories::FilePurpose;
use milestones_middleware::HttpError;
use milestones_planning::attachments::{created, validate_name};
use multer::{Constraints, Error, Multipart, SizeLimit};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::config::AppState;
use crate::routes::attachments::storage;
use crate::routes::attachments::upload::chunks::Chunk;
use crate::storage::Upload;

const OVERHEAD: u64 = 64 * 1024;

fn invalid() -> HttpError {
    DomainError::validation("Send one file in the file field.")
        .with_field("file")
        .into()
}

pub fn large() -> HttpError {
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
    mut upload: Option<&mut Upload>,
    file: &mut (impl AsyncWrite + Unpin),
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
        byte_size += bytes.len() as u64;
        if let Some(upload) = upload.as_deref_mut() {
            upload.cover(byte_size).await?;
        }
        file.write_all(&bytes)
            .await
            .map_err(|error| DomainError::internal("api.attachments.write.failed", error))?;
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
    upload: Option<&mut Upload>,
    file: &mut (impl AsyncWrite + Unpin),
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
    let fields = copy_file(&mut multipart, upload, file).await?;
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
    access: Access,
    scope: AttachmentScope,
    request: Request,
) -> Result<Response, HttpError> {
    let owner = access.owner;
    let (storage, metadata) = storage(state)?;
    // Only this handler consumes a raw body. Multipart enforces both limits while
    // reading frames, independently of Content-Length or the shared JSON limit.
    let limit = state.config.attachment_max_bytes;
    let headers = request.headers();
    let chunk = Chunk::parse(headers, limit)?;
    let length = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
        .unwrap_or(0);
    if length > limit + OVERHEAD {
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
    // Reject foreign paths before allocating storage. Publication rechecks under lock.
    match scope {
        AttachmentScope::Goal(id) => {
            state.planning.goals.get(owner, id).await?;
        }
        AttachmentScope::Work(work) => {
            state
                .planning
                .work
                .get(owner, work.parent, work.item_id)
                .await?;
        }
    }
    let (upload, file, fields, _work) = if let Some(chunk) = chunk {
        let (part, work) = chunk
            .append(
                storage,
                access,
                scope,
                request,
                boundary,
                state.config.attachment_owner_max_bytes,
            )
            .await?;
        if part.offset < part.fields.byte_size {
            let id = part.upload.id;
            let offset = part.offset;
            storage
                .uploads
                .lock()
                .expect("chunk registry")
                .insert(id, part);
            return Ok((
                StatusCode::NO_CONTENT,
                [
                    ("upload-id", id.to_string()),
                    ("upload-offset", offset.to_string()),
                ],
            )
                .into_response());
        }
        (part.upload, part.file, part.fields, Some(work))
    } else {
        // Content-Length includes the multipart boundary and headers. Charge
        // only the file as it arrives, reserving available headroom up front.
        let (mut upload, mut file) = storage
            .start(
                access.actor,
                owner,
                FilePurpose::Attachment,
                state.config.attachment_owner_max_bytes,
                length.saturating_sub(OVERHEAD),
                length.min(limit),
            )
            .await?;
        let fields = match receive(request, boundary, limit, Some(&mut upload), &mut file).await {
            Ok(fields) => fields,
            Err(error) => {
                drop(file);
                upload.discard().await;
                return Err(error);
            }
        };
        (upload, file, fields, None)
    };
    let item = upload
        .save(file, &metadata, scope, fields, Timestamp::now())
        .await?;
    Ok(created(scope, &item).into_response())
}
