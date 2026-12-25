//! What changes a whole account at once: turning encryption on and off, and restoring a backup. The device reads everything, seals or opens it, and sends it
//! back in one request, so an interruption leaves the account as it was.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use milestones_contracts::sealed::{
    DisableEncryptionRequest, EnableEncryptionRequest, FirstSealedDto, PlainRecordDto,
    PlainRecordsDto,
};
use milestones_contracts::{DetailsResponse, ErrorResponse};
use milestones_core::domains::sealed::{RecordKind, SEALED_CONFLICT, SealedChange};
use milestones_core::{DomainError, DomainResult};
use milestones_database::repositories::Tables;
use milestones_middleware::{Caller, HttpError, JsonBody};
use rsauth::admit;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::admission::Work;
use crate::config::AppState;
use crate::routes::sealed::backup::receive;
use crate::routes::sealed::{change, details, envelope, kind};
use crate::sealed::plain::{PlainRecord, fingerprint, read, write};

/// About 100,000 records.
const MAX_BODY: usize = milestones_core::domains::sealed::MAX_SEALED_BODY;

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(plain))
        .routes(routes!(enable))
        .routes(routes!(disable))
        .route_layer(DefaultBodyLimit::max(MAX_BODY))
}

/// A whole account takes too long for the threads that answer requests.
async fn compute<T: Send + 'static>(
    permit: &Arc<Work>,
    work: impl FnOnce() -> DomainResult<T> + Send + 'static,
) -> DomainResult<T> {
    let permit = Arc::clone(permit);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|error| DomainError::internal("api.sealed.worker.failed", error))?
}

async fn records(permit: &Arc<Work>, tables: Tables) -> DomainResult<(String, Vec<PlainRecord>)> {
    compute(permit, move || {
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
    let turn = encryption.conversions.reserve(caller.user_id).await?;
    let permit = Arc::new(encryption.conversions.start(turn).await);
    let mut conversion = encryption.conversion.begin(caller.user_id).await?;
    conversion.require_ready().await?;
    let tables = conversion.tables().await?;
    drop(conversion);
    let (fingerprint, records) = records(&permit, tables).await?;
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
        (status = 422, description = "SHARING_ACTIVE, FILE_MISSING, RECORD_ID_RESERVED or SEALED_QUOTA_EXCEEDED", body = ErrorResponse),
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
    let (input, permit) = receive::<EnableEncryptionRequest>(request, &state, caller).await?;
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
            expected_seq: None,
            history: None,
            kind,
            id,
            version: 1,
            content,
            removed: false,
            file,
        });
    }
    let mut conversion = encryption.conversion.begin(caller.user_id).await?;
    conversion.require_ready().await?;
    let tables = conversion.tables().await?;
    let (fingerprint, records) = records(&permit, tables).await?;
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
        (status = 409, description = "SEALED_HISTORY_CHANGED after a restore, SEALED_CONFLICT when something changed since the records were read, or ACCOUNT_NOT_ENCRYPTED", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Too large", body = ErrorResponse),
        (status = 422, description = "SHARING_ACTIVE, FILE_MISSING, ATTACHMENTS_ORPHANED or RECORD_ID_RESERVED", body = ErrorResponse),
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
    let (input, permit) = receive::<DisableEncryptionRequest>(request, &state, caller).await?;
    let owner = caller.user_id;
    let records = input.records;
    let (tables, sent) = compute(&permit, move || {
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
        let sent: HashSet<_> = records
            .iter()
            .map(|record| (record.kind, record.id))
            .collect();
        if sent.len() != records.len() {
            return Err(
                DomainError::validation("Send every record of the account once.")
                    .with_field("records"),
            );
        }
        Ok((write(owner, &records)?, sent))
    })
    .await?;
    let conversion = encryption.conversion.begin(owner).await?;
    conversion
        .decrypt(input.history, input.seq, sent, &tables)
        .await?;
    tracing::info!(user_id = %owner, "api.sealed.disabled");
    Ok(StatusCode::NO_CONTENT)
}
