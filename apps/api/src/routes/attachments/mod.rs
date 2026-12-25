//! File transfer helpers for sealed files and staged imports.

use axum::body::Body;
use axum::http::StatusCode;
use futures_util::stream;
use milestones_middleware::HttpError;
use tokio::fs::File;
use tokio::io::AsyncReadExt;

use crate::{AppState, LocalAttachments};

pub(super) fn storage(state: &AppState) -> Result<&LocalAttachments, HttpError> {
    state.attachments.as_deref().ok_or(HttpError::Status {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: "Attachment storage is unavailable.",
        code: "ATTACHMENTS_UNAVAILABLE",
    })
}

pub(super) fn large() -> HttpError {
    HttpError::Status {
        status: StatusCode::PAYLOAD_TOO_LARGE,
        message: "The upload exceeds the configured size limit.",
        code: "PAYLOAD_TOO_LARGE",
    }
}

pub(super) fn body(file: File) -> Body {
    Body::from_stream(stream::try_unfold(file, |mut file| async move {
        let mut buffer = Vec::with_capacity(64 * 1024);
        let count = file.read_buf(&mut buffer).await?;
        Ok::<_, std::io::Error>((count > 0).then_some((buffer, file)))
    }))
}
