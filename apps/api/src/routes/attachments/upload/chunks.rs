use std::str::FromStr;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use milestones_core::{Access, AttachmentFields, AttachmentScope, DomainError};
use milestones_middleware::HttpError;
use tokio::fs::File;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

use crate::LocalAttachments;
use crate::admission::Work;
use crate::routes::attachments::upload::{large, receive};
use crate::storage::PartialUpload;

const MAX_CHUNK: u64 = 4 * 1024 * 1024;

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
        access: Access,
        scope: AttachmentScope,
        request: Request,
        boundary: String,
    ) -> Result<(PartialUpload, Work), HttpError> {
        let turn = storage.chunks.reserve(access.actor).await?;
        let (mut writer, reader) = storage.scratch().await?;
        let mut fields = read_chunk(
            request,
            boundary,
            MAX_CHUNK.min(self.length - self.offset),
            Duration::from_secs(60),
            &mut writer,
        )
        .await?;
        if fields.byte_size == 0 {
            return Err(invalid());
        }
        writer
            .flush()
            .await
            .map_err(|error| DomainError::internal("api.attachments.chunk.flush", error))?;
        drop(writer);
        let work = storage.chunks.start(turn).await;
        let end = self.offset + fields.byte_size;
        fields.byte_size = self.length;
        let mut session = match self.id {
            Some(id) => resume(storage, id, access, scope, self.offset, &fields)?,
            None => {
                let slot = storage.reserve_chunk_slot(access.actor).ok_or_else(busy)?;
                let (upload, file) = storage.begin(access.owner).await?;
                PartialUpload {
                    slot,
                    upload,
                    file,
                    scope,
                    fields,
                    offset: 0,
                    updated: Instant::now(),
                }
            }
        };
        let appended = async {
            let count = tokio::io::copy(&mut File::from_std(reader), &mut session.file).await?;
            if self.offset + count != end {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            session.file.flush().await
        }
        .await;
        if let Err(error) = appended {
            session.upload.discard().await;
            return Err(DomainError::internal("api.attachments.chunk.write", error).into());
        }
        session.offset = end;
        session.updated = Instant::now();
        Ok((session, work))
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
    access: Access,
    scope: AttachmentScope,
    offset: u64,
    fields: &AttachmentFields,
) -> Result<PartialUpload, HttpError> {
    let mut sessions = storage.uploads.lock().expect("chunk registry");
    let session = sessions
        .get(&id)
        .filter(|s| {
            s.slot.actor == access.actor
                && s.upload.owner == access.owner
                && s.scope == scope
                && !s.expired()
        })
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
    writer: &mut (impl AsyncWrite + Unpin),
) -> Result<AttachmentFields, HttpError> {
    tokio::time::timeout(deadline, receive(request, boundary, limit, writer))
        .await
        .map_err(|_| HttpError::Status {
            status: StatusCode::REQUEST_TIMEOUT,
            code: "UPLOAD_TIMEOUT",
            message: "The chunk timed out. Retry at the last acknowledged offset.",
        })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use futures_util::stream;

    #[tokio::test]
    async fn stalled_chunk_times_out_before_append() {
        let frames = stream::pending::<Result<Vec<u8>, std::io::Error>>();
        let request = Request::new(Body::from_stream(frames));
        let result = read_chunk(
            request,
            "boundary".into(),
            16,
            Duration::from_millis(5),
            &mut Vec::new(),
        )
        .await;
        assert!(matches!(
            result,
            Err(HttpError::Status {
                status: StatusCode::REQUEST_TIMEOUT,
                ..
            })
        ));
    }
}
