//! Re-encode supported images without exposing the original file or its metadata.

use std::io::{BufReader, Cursor, Read, Seek};

use axum::http::StatusCode;
use axum::http::header::{CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::response::{IntoResponse, Response};
use image::{ImageFormat, ImageReader, Limits};
use milestones_core::DomainError;
use milestones_middleware::HttpError;
use tokio::fs::File;
use tokio::sync::Semaphore;

const EDGE: u32 = 320;
const MAX_INPUT: u64 = 25 * 1024 * 1024;
static SLOTS: Semaphore = Semaphore::const_new(2);

fn unsupported() -> HttpError {
    HttpError::Status {
        status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
        message: "Preview unavailable. Download the original file.",
        code: "PREVIEW_UNAVAILABLE",
    }
}

fn render(input: impl Read + Seek) -> Result<Vec<u8>, HttpError> {
    let mut reader = ImageReader::new(BufReader::new(input))
        .with_guessed_format()
        .map_err(|error| DomainError::internal("api.attachments.preview.read", error))?;
    if !matches!(reader.format(), Some(ImageFormat::Jpeg | ImageFormat::Png)) {
        return Err(unsupported());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(80 * 1024 * 1024);
    reader.limits(limits);
    let mut image = reader.decode().map_err(|_| unsupported())?;
    if image.width().max(image.height()) > EDGE {
        image = image.thumbnail(EDGE, EDGE);
    }
    let mut output = Cursor::new(Vec::new());
    image
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|error| DomainError::internal("api.attachments.preview.encode", error))?;
    Ok(output.into_inner())
}

pub async fn response(file: File, size: u64) -> Result<Response, HttpError> {
    if size > MAX_INPUT {
        return Err(unsupported());
    }
    let slot = SLOTS.try_acquire().map_err(|_| HttpError::Status {
        status: StatusCode::TOO_MANY_REQUESTS,
        message: "Image previews are busy. Try again shortly.",
        code: "PREVIEW_BUSY",
    })?;
    let input = file.into_std().await;
    let bytes = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        render(input)
    })
    .await
    .map_err(|error| DomainError::internal("api.attachments.preview.worker", error))??;
    Ok((
        [
            (CONTENT_TYPE, "image/png"),
            (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;

    #[test]
    fn previews_fit_within_bounds_and_reject_bad_inputs() {
        for (width, height, format, expected) in [
            (40, 80, ImageFormat::Png, (40, 80)),
            (480, 960, ImageFormat::Jpeg, (160, EDGE)),
        ] {
            let mut input = Cursor::new(Vec::new());
            DynamicImage::new_rgb8(width, height)
                .write_to(&mut input, format)
                .unwrap();
            let bytes = render(Cursor::new(input.into_inner())).expect("thumbnail");
            let output = image::load_from_memory_with_format(&bytes, ImageFormat::Png).unwrap();
            assert_eq!((output.width(), output.height()), expected);
        }
        let mut wide = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(8193, 1)
            .write_to(&mut wide, ImageFormat::Png)
            .unwrap();
        assert!(render(Cursor::new(wide.into_inner())).is_err());
        assert!(render(Cursor::new(b"<svg></svg>")).is_err());
        assert!(render(Cursor::new(b"\x89PNG\r\n\x1a\n")).is_err());
    }
}
