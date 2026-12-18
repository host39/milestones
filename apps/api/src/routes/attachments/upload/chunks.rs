use std::str::FromStr;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use milestones_core::{AttachmentFields, AttachmentScope, DomainError};
use milestones_middleware::HttpError;
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::LocalAttachments;
use crate::routes::attachments::upload::{large, receive};
use crate::storage::PartialUpload;

const MAX_CHUNK: u64 = 4 * 1024 * 1024;
static RECEIVERS: Semaphore = Semaphore::const_new(4);

pub(super) struct Chunk {
    id: Option<Uuid>,
    offset: u64,
    length: u64,
}

fn invalid() -> HttpError {
    DomainError::validation("Use a valid Upload-Length, Upload-Offset and Upload-Id.").into()
}

fn header<T: FromStr>(headers: &HeaderMap, name: &str) -> Result<Option<T>, HttpError> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid());
    }
    value
        .to_str()
        .ok()
        .and_then(|raw| raw.parse().ok())
        .map(Some)
        .ok_or_else(invalid)
}

impl Chunk {
    pub(super) fn parse(headers: &HeaderMap, limit: u64) -> Result<Option<Self>, HttpError> {
        let id = header(headers, "upload-id")?;
        let offset = header::<u64>(headers, "upload-offset")?;
        let length = header::<u64>(headers, "upload-length")?;
        match (offset, length) {
            (None, None) if id.is_none() => Ok(None),
            (_, Some(length)) if length > limit => Err(large()),
            (Some(offset), Some(length)) if offset < length && id.is_some() == (offset != 0) => {
                Ok(Some(Self { id, offset, length }))
            }
            _ => Err(invalid()),
        }
    }

    pub(super) async fn append(
        self,
        storage: &LocalAttachments,
        owner: Uuid,
        scope: AttachmentScope,
        request: Request,
        boundary: String,
    ) -> Result<PartialUpload, HttpError> {
        let (mut fields, bytes) = read_chunk(
            request,
            boundary,
            MAX_CHUNK.min(self.length - self.offset),
            Duration::from_secs(60),
        )
        .await?;
        if fields.byte_size == 0 {
            return Err(invalid());
        }
        let end = self.offset + fields.byte_size;
        fields.byte_size = self.length;
        let mut session = match self.id {
            Some(id) => resume(storage, id, owner, scope, self.offset, &fields)?,
            None => {
                let slot = storage.reserve_chunk_slot(owner).ok_or_else(busy)?;
                let (upload, file) = storage.begin(owner).await?;
                PartialUpload {
                    _slot: slot,
                    upload,
                    file,
                    scope,
                    fields,
                    offset: 0,
                    updated: Instant::now(),
                }
            }
        };
        if let Err(error) = session.file.write_all(&bytes).await {
            session.upload.discard().await;
            return Err(DomainError::internal("api.attachments.chunk.write", error).into());
        }
        session.offset = end;
        session.updated = Instant::now();
        Ok(session)
    }
}

fn busy() -> HttpError {
    HttpError::Status {
        status: StatusCode::TOO_MANY_REQUESTS,
        code: "UPLOAD_BUSY",
        message: "Too many uploads in progress. Try again later.",
    }
}

fn resume(
    storage: &LocalAttachments,
    id: Uuid,
    owner: Uuid,
    scope: AttachmentScope,
    offset: u64,
    fields: &AttachmentFields,
) -> Result<PartialUpload, HttpError> {
    let mut sessions = storage.uploads.lock().expect("chunk registry");
    let session = sessions
        .get(&id)
        .filter(|s| s.upload.owner == owner && s.scope == scope && !s.expired())
        .ok_or_else(|| DomainError::not_found("Upload", id.to_string()))?;
    if session.offset != offset || session.fields != *fields {
        return Err(HttpError::Status {
            status: StatusCode::CONFLICT,
            code: "UPLOAD_CONFLICT",
            message: "Use the expected offset and the original file details.",
        });
    }
    Ok(sessions.remove(&id).expect("matched upload"))
}

// Read at most one chunk before touching a pending file. Malformed or stalled
// requests leave all previously acknowledged bytes available for retry.
async fn read_chunk(
    request: Request,
    boundary: String,
    limit: u64,
    deadline: Duration,
) -> Result<(AttachmentFields, Vec<u8>), HttpError> {
    let _slot = RECEIVERS.try_acquire().map_err(|_| busy())?;
    let mut bytes = Vec::new();
    let fields = tokio::time::timeout(deadline, receive(request, boundary, limit, &mut bytes))
        .await
        .map_err(|_| HttpError::Status {
            status: StatusCode::REQUEST_TIMEOUT,
            code: "UPLOAD_TIMEOUT",
            message: "The chunk timed out. Retry at the last acknowledged offset.",
        })??;
    Ok((fields, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use futures_util::stream;

    #[tokio::test]
    async fn stalled_chunk_releases_receiver() {
        let frames = stream::pending::<Result<Vec<u8>, std::io::Error>>();
        let request = Request::new(Body::from_stream(frames));
        let result = read_chunk(request, "boundary".into(), 16, Duration::from_millis(5)).await;
        assert!(matches!(
            result,
            Err(HttpError::Status {
                status: StatusCode::REQUEST_TIMEOUT,
                ..
            })
        ));
        assert_eq!(RECEIVERS.available_permits(), 4);
    }
}
