//! What changes a whole account at once: turning encryption on and off, and restoring a backup. The device reads everything, seals or opens it, and sends it
//! back in one request, so an interruption leaves the account as it was.

use std::collections::HashSet;
use std::time::Duration;

use axum::Json;
use axum::extract::{DefaultBodyLimit, FromRequest, Request, State};
use axum::http::StatusCode;
use milestones_contracts::sealed::{
    DisableEncryptionRequest, EnableEncryptionRequest, FirstSealedDto, PlainRecordDto,
    PlainRecordsDto, SaveSealedRequest,
};
use milestones_contracts::{DetailsResponse, ErrorResponse};
use milestones_core::domains::sealed::{RecordKind, SEALED_CONFLICT, SealedChange};
use milestones_core::{DomainError, DomainResult};
use milestones_database::repositories::Tables;
use milestones_middleware::{Caller, HttpError, JsonBody};
use rsauth::admit;
use serde::de::DeserializeOwned;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::sealed::{change, details, envelope, kind};
use crate::sealed::plain::{PlainRecord, fingerprint, read, write};

/// About 100,000 records.
const MAX_BODY: usize = 128 * 1024 * 1024;
const RECEIVE: Duration = Duration::from_secs(5 * 60);

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(plain))
        .routes(routes!(enable))
        .routes(routes!(disable))
        .routes(routes!(restore))
        .route_layer(DefaultBodyLimit::max(MAX_BODY))
}

async fn receive<T: DeserializeOwned>(request: Request, state: &AppState) -> Result<T, HttpError> {
    let body = JsonBody::<T>::from_request(request, state);
    let JsonBody(input) =
        tokio::time::timeout(RECEIVE, body)
            .await
            .map_err(|_| HttpError::Status {
                status: StatusCode::REQUEST_TIMEOUT,
                message: "The request took too long",
                code: "REQUEST_TIMEOUT",
            })??;
    Ok(input)
}

/// A whole account takes too long for the threads that answer requests.
async fn compute<T: Send + 'static>(
    work: impl FnOnce() -> DomainResult<T> + Send + 'static,
) -> DomainResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| DomainError::internal("api.sealed.worker.failed", error))?
}

async fn records(tables: Tables) -> DomainResult<(String, Vec<PlainRecord>)> {
    compute(move || {
        let records = read(&tables)?;
        Ok((fingerprint(&records)?, records))
    })
    .await
}

/// Everything the account has, for its device to seal.
#[utoipa::path(
    get, path = "/api/v1/sealed/plain", tag = "encryption", operation_id = "getPlainRecords",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, body = DetailsResponse<PlainRecordsDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "ACCOUNT_ENCRYPTED already, or ENCRYPTION_OFF without a vault", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 422, description = "SHARING_ACTIVE", body = ErrorResponse),
        (status = 429, description = "ENCRYPTION_BUSY", body = ErrorResponse),
        (status = 503, description = "This server does not offer encryption", body = ErrorResponse)
    )
)]
async fn plain(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<DetailsResponse<PlainRecordsDto>>, HttpError> {
    let encryption = &state.encryption;
    encryption.require_vault(caller.user_id).await?;
    let _permit = encryption.convert()?;
    let mut conversion = encryption.conversion.begin(caller.user_id).await?;
    conversion.require_ready().await?;
    let tables = conversion.tables().await?;
    drop(conversion);
    let (fingerprint, records) = records(tables).await?;
    Ok(details(PlainRecordsDto {
        fingerprint,
        records: records
            .into_iter()
            .map(|record| PlainRecordDto {
                kind: record.kind.as_str().to_owned(),
                id: record.id,
                content: record.content,
            })
            .collect(),
    }))
}

/// Replaces the plaintext of the account with sealed records.
#[utoipa::path(
    post, path = "/api/v1/sealed/enable", tag = "encryption", operation_id = "enableEncryption",
    security(("bearerAuth" = [])),
    request_body = EnableEncryptionRequest,
    responses(
        (status = 204, description = "The account is encrypted"),
        (status = 400, description = "The records are not exactly those of the account", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "SEALED_CONFLICT when something changed since the records were read, ENCRYPTION_KEY_REPLACED, ENCRYPTION_OFF or ACCOUNT_ENCRYPTED", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "SHARING_ACTIVE or FILE_MISSING", body = ErrorResponse),
        (status = 429, description = "ENCRYPTION_BUSY", body = ErrorResponse),
        (status = 503, description = "This server does not offer encryption", body = ErrorResponse)
    )
)]
async fn enable(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, HttpError> {
    let encryption = &state.encryption;
    let vault = encryption.require_vault(caller.user_id).await?;
    let _permit = encryption.convert()?;
    let input: EnableEncryptionRequest = receive(request, &state).await?;
    let mut changes = Vec::with_capacity(input.records.len());
    for record in input.records {
        let FirstSealedDto {
            kind: name,
            id,
            content,
            file_id: file,
        } = record;
        let kind = kind(&name)?;
        if file.is_some() != (kind == RecordKind::Attachment) {
            return Err(DomainError::validation("Name the file of each attachment.")
                .with_field("fileId")
                .into());
        }
        let content = envelope(content)?;
        admit(Some(&vault), Some(&content.kid)).map_err(crate::sealed::refused)?;
        changes.push(SealedChange {
            space: caller.user_id,
            kind,
            id,
            version: 1,
            content: Some(content),
            file,
        });
    }
    let mut conversion = encryption.conversion.begin(caller.user_id).await?;
    conversion.require_ready().await?;
    let tables = conversion.tables().await?;
    let (fingerprint, records) = records(tables).await?;
    if fingerprint != input.fingerprint {
        return Err(DomainError::business_rule(
            "Something changed in the meantime. Try again.",
            SEALED_CONFLICT,
        )
        .into());
    }
    // The server cannot read what it gets, but it can tell that nothing is missing.
    let expected: HashSet<_> = records
        .iter()
        .map(|record| (record.kind, record.id))
        .collect();
    let sent: HashSet<_> = changes
        .iter()
        .map(|change| (change.kind, change.id))
        .collect();
    if sent != expected || sent.len() != changes.len() {
        return Err(
            DomainError::validation("Send every record of the account once.")
                .with_field("records")
                .into(),
        );
    }
    conversion.encrypt(&changes).await?;
    tracing::info!(user_id = %caller.user_id, records = changes.len(), "api.sealed.enabled");
    Ok(StatusCode::NO_CONTENT)
}

/// Replaces the sealed records of the account with plaintext. The device deletes the vault after
/// this.
#[utoipa::path(
    post, path = "/api/v1/sealed/disable", tag = "encryption", operation_id = "disableEncryption",
    security(("bearerAuth" = [])),
    request_body = DisableEncryptionRequest,
    responses(
        (status = 204, description = "The account is not encrypted anymore"),
        (status = 400, description = "Invalid records", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 409, description = "SEALED_CONFLICT when something changed since the records were read, or ACCOUNT_NOT_ENCRYPTED", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "SHARING_ACTIVE or FILE_MISSING", body = ErrorResponse),
        (status = 429, description = "ENCRYPTION_BUSY", body = ErrorResponse)
    )
)]
async fn disable(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, HttpError> {
    let encryption = &state.encryption;
    encryption.service.require_encrypted(caller.user_id).await?;
    let _permit = encryption.convert()?;
    let input: DisableEncryptionRequest = receive(request, &state).await?;
    let owner = caller.user_id;
    let records = input.records;
    let tables = compute(move || {
        let records = records
            .into_iter()
            .map(|record| {
                Ok(PlainRecord {
                    kind: kind(&record.kind)?,
                    id: record.id,
                    content: record.content,
                })
            })
            .collect::<DomainResult<Vec<_>>>()?;
        write(owner, &records)
    })
    .await?;
    let conversion = encryption.conversion.begin(owner).await?;
    conversion.decrypt(input.seq, &tables).await?;
    tracing::info!(user_id = %owner, "api.sealed.disabled");
    Ok(StatusCode::NO_CONTENT)
}

/// Saves the sealed records of a backup that a device restores, all of them or none. It is the
/// same as saving other changes, without the limit for one upload.
#[utoipa::path(
    post, path = "/api/v1/sealed/restore", tag = "encryption", operation_id = "restoreSealedRecords",
    security(("bearerAuth" = [])),
    request_body = SaveSealedRequest,
    responses(
        (status = 204, description = "Saved"),
        (status = 400, description = "Invalid record", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "The role does not allow one of the changes", body = ErrorResponse),
        (status = 404, description = "No such space", body = ErrorResponse),
        (status = 409, description = "SEALED_CONFLICT when a version is not the next one, ENCRYPTION_KEY_REPLACED for another key than the current one, ENCRYPTION_OFF", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "FILE_MISSING", body = ErrorResponse),
        (status = 429, description = "ENCRYPTION_BUSY", body = ErrorResponse),
        (status = 503, description = "This server does not offer encryption", body = ErrorResponse)
    )
)]
async fn restore(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> Result<StatusCode, HttpError> {
    let encryption = &state.encryption;
    encryption.service.require_encrypted(caller.user_id).await?;
    let _permit = encryption.convert()?;
    let input: SaveSealedRequest = receive(request, &state).await?;
    let changes = input
        .changes
        .into_iter()
        .map(change)
        .collect::<DomainResult<Vec<_>>>()?;
    let spaces = encryption
        .service
        .check_restored(caller.user_id, &changes)
        .await?;
    encryption.admit(caller.user_id, &spaces, &changes).await?;
    encryption
        .service
        .push(caller.user_id, &spaces, &changes)
        .await?;
    tracing::info!(user_id = %caller.user_id, changes = changes.len(), "api.sealed.restored");
    Ok(StatusCode::NO_CONTENT)
}
