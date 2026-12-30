use axum::extract::{FromRequestParts, RawPathParams};
use axum::http::header::IF_MATCH;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use jiff::civil::Date;
use milestones_contracts::TaskTargetDto;
use milestones_core::{
    DEFAULT_PAGE_SIZE, DomainError, DomainResult, Edit, PaginationOptions, Shared, TaskFilter,
    ViewFilter, WorkParent, WorkScope,
};
use milestones_middleware::HttpError;
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::{Uuid, Variant, Version, fmt::Hyphenated};

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct Page {
    #[param(default = json!(DEFAULT_PAGE_SIZE), minimum = 1, maximum = 100)]
    pub limit: Option<u32>,
    #[param(
        default = json!(0),
        format = Int64,
        minimum = 0,
        maximum = 4_294_967_295u32
    )]
    pub offset: Option<u32>,
}

impl Page {
    pub fn options(self) -> Result<PaginationOptions, DomainError> {
        let defaults = PaginationOptions::default();
        let limit = self.limit.unwrap_or(defaults.limit);
        if !(1..=100).contains(&limit) {
            return Err(
                DomainError::validation("Enter a limit between 1 and 100.").with_field("limit")
            );
        }
        Ok(PaginationOptions {
            limit,
            offset: self.offset.unwrap_or(defaults.offset),
        })
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct Filters {
    #[param(ignore)]
    limit: Option<u32>,
    #[param(ignore)]
    offset: Option<u32>,
    /// Omit to show all siblings, or use the saved filter on view routes. Empty text shows all.
    /// Use spaces for AND, commas for OR within a field,
    /// and a leading minus for NOT. Relative dates use the UTC calendar day.
    /// Iteration predicates match any live iteration field assigned to the task.
    /// Use iteration:@current for a cycle containing today (both dates inclusive),
    /// iteration:@next for the first future cycle, or iteration:@previous for the latest ended cycle.
    /// During a break there is no current cycle.
    /// Estimate points use estimate:>3 or estimate:0. Use has:estimate or no:estimate
    /// to distinguish assigned points (including zero) from an unset estimate.
    /// Number fields use number.<field-uuid>:>=3, with =, <, <=, > or >=.
    /// The field must be a live Number field in this project. An unset value only matches a negated clause.
    /// Date fields use date.<field-uuid>:<=@today+7d with the same comparisons as start and due.
    /// Use has:date.<field-uuid> and no:date.<field-uuid> to test whether a Date field is set.
    /// Label names and project goal titles match exactly, including case.
    /// Use assignee:<username> or assignee:@me for who works on a task, and no:assignee for nobody.
    /// Quote spaces and commas. Use has:label, no:label, has:goal or no:goal for presence.
    #[param(
        max_length = 2048,
        example = "is:open number.018d0000-0000-7000-8000-000000000001:>=3"
    )]
    filter: Option<String>,
}

impl Filters {
    fn page(&self) -> DomainResult<PaginationOptions> {
        Page {
            limit: self.limit,
            offset: self.offset,
        }
        .options()
    }

    pub fn siblings(self, account: Uuid) -> DomainResult<(TaskFilter, PaginationOptions)> {
        let page = self.page()?;
        let filter = TaskFilter::parse_at(
            self.filter.as_deref().unwrap_or_default(),
            milestones_core::clock::now(),
        )?;
        Ok((filter.seen_by(account), page))
    }

    pub fn resolve(self, account: Uuid) -> DomainResult<(ViewFilter, PaginationOptions)> {
        let page = self.page()?;
        let today = jiff::tz::Offset::UTC
            .to_datetime(milestones_core::clock::now())
            .date();
        Ok((
            ViewFilter::parse(self.filter.as_deref(), today, account)?,
            page,
        ))
    }
}

pub fn date(field: &str, value: Option<String>) -> DomainResult<Option<Date>> {
    value.map(|value| calendar_date(field, &value)).transpose()
}

pub fn calendar_date(field: &str, value: &str) -> DomainResult<Date> {
    // Jiff accepts a datetime as a date. The wire format is exclusively YYYY-MM-DD.
    value
        .parse::<Date>()
        .ok()
        .filter(|day| day.to_string() == value)
        .ok_or_else(|| {
            DomainError::validation("Enter a valid date in YYYY-MM-DD format.").with_field(field)
        })
}

fn uuid(field: &str, value: &str) -> Result<Uuid, DomainError> {
    Uuid::try_parse(value)
        .map_err(|_| DomainError::validation("Enter a valid ID.").with_field(field))
}

async fn path_params<S: Send + Sync>(parts: &mut Parts, state: &S) -> DomainResult<RawPathParams> {
    RawPathParams::from_request_parts(parts, state)
        .await
        .map_err(|_| DomainError::validation("Enter a valid ID."))
}

fn named_id(params: &RawPathParams, field: &str) -> DomainResult<Uuid> {
    let (_, value) = params
        .iter()
        .find(|(key, _)| *key == field)
        .ok_or_else(|| DomainError::validation("Enter a valid ID.").with_field(field))?;
    uuid(field, value)
}

pub fn record_id(field: &str, value: &str) -> DomainResult<Uuid> {
    value
        .parse::<Hyphenated>()
        .ok()
        .map(Hyphenated::into_uuid)
        .filter(|id| {
            id.get_variant() == Variant::RFC4122 && id.get_version() == Some(Version::SortRand)
        })
        .ok_or_else(|| DomainError::validation("Enter a UUIDv7 ID.").with_field(field))
}

pub fn selectors(field: &str, input: Option<&str>) -> DomainResult<Vec<Uuid>> {
    let Some(input) = input else {
        return Ok(Vec::new());
    };
    // Services allow at most 50 selected IDs. Stop once they must reject.
    let mut ids = input
        .split(',')
        .take(51)
        .map(|value| record_id(field, value))
        .collect::<DomainResult<Vec<_>>>()?;
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(DomainError::validation("Select each ID once.").with_field(field));
    }
    Ok(ids)
}

fn positive_revision(value: &str) -> Option<i64> {
    if value.starts_with(['0', '+']) {
        return None;
    }
    value.parse::<i64>().ok().filter(|n| *n > 0)
}

pub fn task_revision(field: &str, value: &str) -> DomainResult<i64> {
    positive_revision(value)
        .ok_or_else(|| DomainError::validation("Enter a positive task revision.").with_field(field))
}

pub fn task_targets(items: Vec<TaskTargetDto>) -> DomainResult<Vec<(Uuid, i64)>> {
    items
        .into_iter()
        .map(|item| {
            Ok((
                record_id("id", &item.id)?,
                task_revision("revision", &item.revision)?,
            ))
        })
        .collect()
}

pub struct ProjectId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for ProjectId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        let (_, value) = params
            .iter()
            .next()
            .ok_or_else(|| DomainError::validation("Enter a project ID."))?;
        Ok(Self(record_id("projectId", value)?))
    }
}

pub struct ResourceId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for ResourceId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        let (field, value) = params
            .iter()
            .next()
            .ok_or_else(|| DomainError::validation("Enter a valid ID."))?;
        Ok(Self(uuid(field, value)?))
    }
}

fn strict_id(params: &RawPathParams, field: &str) -> DomainResult<Uuid> {
    let (_, value) = params
        .iter()
        .find(|(key, _)| *key == field)
        .ok_or_else(|| DomainError::validation("Enter a valid ID.").with_field(field))?;
    record_id(field, value)
}

pub struct ValueIds {
    pub project_id: Uuid,
    pub task_id: Uuid,
    pub field_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for ValueIds {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self {
            project_id: strict_id(&params, "projectId")?,
            task_id: strict_id(&params, "taskId")?,
            field_id: strict_id(&params, "fieldId")?,
        })
    }
}

pub struct FieldIds {
    pub project_id: Uuid,
    pub field_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for FieldIds {
    type Rejection = HttpError;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self {
            project_id: strict_id(&params, "projectId")?,
            field_id: strict_id(&params, "fieldId")?,
        })
    }
}

pub struct IterationIds {
    pub project_id: Uuid,
    pub field_id: Uuid,
    pub iteration_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for IterationIds {
    type Rejection = HttpError;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self {
            project_id: strict_id(&params, "projectId")?,
            field_id: strict_id(&params, "fieldId")?,
            iteration_id: strict_id(&params, "iterationId")?,
        })
    }
}

pub struct ViewIds {
    pub project_id: Uuid,
    pub view_id: Uuid,
}

impl ViewIds {
    fn parse(params: &RawPathParams) -> DomainResult<Self> {
        Ok(Self {
            project_id: named_id(params, "projectId")?,
            view_id: named_id(params, "viewId")?,
        })
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ViewIds {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self::parse(&params)?)
    }
}

pub struct ViewOptionIds {
    pub view: ViewIds,
    pub option_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for ViewOptionIds {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self {
            view: ViewIds::parse(&params)?,
            option_id: strict_id(&params, "optionId")?,
        })
    }
}

pub struct ViewMovePath {
    pub ids: ViewIds,
    pub earlier: bool,
}

impl<S: Send + Sync> FromRequestParts<S> for ViewMovePath {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        let ids = ViewIds::parse(&params)?;
        let earlier = match params.iter().find(|(key, _)| *key == "direction") {
            Some((_, "earlier")) => true,
            Some((_, "later")) => false,
            _ => {
                return Err(DomainError::validation("Choose earlier or later.")
                    .with_field("direction")
                    .into());
            }
        };
        Ok(Self { ids, earlier })
    }
}

pub struct TaskIds {
    pub project_id: Uuid,
    pub task_id: Uuid,
}

impl TaskIds {
    fn parse(params: &RawPathParams) -> DomainResult<Self> {
        Ok(Self {
            project_id: named_id(params, "projectId")?,
            task_id: named_id(params, "taskId")?,
        })
    }

    pub fn scope(self) -> WorkScope {
        WorkScope {
            parent: WorkParent::Project(self.project_id),
            item_id: self.task_id,
        }
    }

    pub fn into_parent(self) -> WorkParent {
        WorkParent::Task {
            project_id: self.project_id,
            task_id: self.task_id,
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for TaskIds {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self::parse(&params)?)
    }
}

pub struct SubtaskIds {
    pub parent: WorkParent,
    pub subtask_id: Uuid,
}

impl<S: Send + Sync> FromRequestParts<S> for SubtaskIds {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self {
            parent: TaskIds::parse(&params)?.into_parent(),
            subtask_id: named_id(&params, "subtaskId")?,
        })
    }
}

impl SubtaskIds {
    pub fn scope(self) -> WorkScope {
        WorkScope {
            parent: self.parent,
            item_id: self.subtask_id,
        }
    }
}

/// The goal or project a path belongs to.
pub async fn shared_target<S: Send + Sync>(parts: &mut Parts, state: &S) -> DomainResult<Shared> {
    let params = path_params(parts, state).await?;
    if params.iter().any(|(key, _)| key == "goalId") {
        named_id(&params, "goalId").map(Shared::Goal)
    } else {
        named_id(&params, "projectId").map(Shared::Project)
    }
}

/// An account in the people of a goal or project.
pub struct AccountId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for AccountId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self(named_id(&params, "accountId")?))
    }
}

pub struct CommentId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for CommentId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self(named_id(&params, "commentId")?))
    }
}

/// A status update of a goal or project.
pub struct UpdateId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for UpdateId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self(named_id(&params, "updateId")?))
    }
}

pub struct TaskId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for TaskId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self(named_id(&params, "taskId")?))
    }
}

pub struct AssignmentId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for AssignmentId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self(named_id(&params, "assignmentId")?))
    }
}

pub struct IfMatch(i64);

impl IfMatch {
    pub fn revision(&self) -> i64 {
        self.0
    }

    pub fn edit(self, owner: Uuid, id: Uuid) -> Edit {
        Edit {
            owner,
            actor: owner,
            id,
            expected_revision: self.0,
            at: milestones_core::clock::now(),
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, HttpError> {
        revision(&parts.headers).map(IfMatch)
    }
}

fn revision(headers: &HeaderMap) -> Result<i64, HttpError> {
    let mut values = headers.get_all(IF_MATCH).iter();
    let value = values.next().ok_or(HttpError::Status {
        status: StatusCode::PRECONDITION_REQUIRED,
        message: "Send the resource's ETag in If-Match.",
        code: "PRECONDITION_REQUIRED",
    })?;
    value
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix('"')?.strip_suffix('"'))
        .filter(|_| values.next().is_none())
        .and_then(positive_revision)
        .ok_or_else(|| {
            DomainError::validation("If-Match must contain one quoted positive revision.")
                .with_field("If-Match")
                .into()
        })
}

pub struct FieldRevision(pub i64);

impl<S: Send + Sync> FromRequestParts<S> for FieldRevision {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, HttpError> {
        let mut values = parts.headers.get_all("X-Field-Revision").iter();
        let value = values.next().ok_or(HttpError::Status {
            status: StatusCode::PRECONDITION_REQUIRED,
            message: "Send the field's revision in X-Field-Revision.",
            code: "PRECONDITION_REQUIRED",
        })?;
        value
            .to_str()
            .ok()
            .filter(|_| values.next().is_none())
            .and_then(positive_revision)
            .map(Self)
            .ok_or_else(|| {
                DomainError::validation(
                    "X-Field-Revision must contain one unquoted positive revision.",
                )
                .with_field("X-Field-Revision")
                .into()
            })
    }
}

pub struct BackupId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for BackupId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self(named_id(&params, "backupId")?))
    }
}

pub struct AttachmentId(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for AttachmentId {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, HttpError> {
        let params = path_params(parts, state).await?;
        Ok(Self(named_id(&params, "attachmentId")?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::http::HeaderValue;
    use axum::response::IntoResponse;

    #[test]
    fn accepts_one_strong_canonical_revision() {
        let mut headers = HeaderMap::new();
        assert_eq!(
            revision(&headers).unwrap_err().into_response().status(),
            StatusCode::PRECONDITION_REQUIRED
        );
        for valid in [1, 42, i64::MAX] {
            headers.insert(IF_MATCH, format!("\"{valid}\"").parse().expect("header"));
            assert_eq!(revision(&headers).expect("revision"), valid);
        }
        headers.append(IF_MATCH, HeaderValue::from_static("\"1\""));
        assert_eq!(
            revision(&headers).unwrap_err().into_response().status(),
            StatusCode::BAD_REQUEST
        );
        for invalid in [
            "",
            "1",
            "*",
            "W/\"1\"",
            "\"0\"",
            "\"01\"",
            "\"+1\"",
            "\"-1\"",
            "\"1\", \"2\"",
            "\" 1\"",
            "\"9223372036854775808\"",
        ] {
            headers.insert(IF_MATCH, HeaderValue::from_static(invalid));
            assert_eq!(
                revision(&headers).unwrap_err().into_response().status(),
                StatusCode::BAD_REQUEST,
                "{invalid}"
            );
        }
    }
}
