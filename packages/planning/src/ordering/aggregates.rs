use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::response::IntoResponse;
use jiff::tz::Offset;
use milestones_contracts::{
    AggregateGroupDto, DetailsResponse, ErrorResponse, NumberStatsDto, ViewAggregatesDto,
};
use milestones_core::{
    AggregateBy, AggregateField, AggregateGroup, DomainError, DomainResult, NumberStats, ViewFilter,
};
use milestones_middleware::{HttpError, VIEW_REVISION_HEADER};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::Planning;
use crate::access::CanView;
use crate::input::{ViewIds, record_id};
use crate::tasks;

pub(super) fn router() -> OpenApiRouter<Planning> {
    OpenApiRouter::new().routes(routes!(get))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AggregateQuery {
    /// Use estimate or `number.<field-uuid>` for a live Number field in the project.
    #[param(max_length = 43, example = "estimate")]
    field: String,
    /// Use status or priority to include a breakdown by group.
    group_by: Option<String>,
    /// Omit to apply the saved filter. Empty text includes all live tasks.
    #[param(max_length = 2048)]
    filter: Option<String>,
}

impl AggregateQuery {
    fn selection(&self) -> DomainResult<(AggregateField, Option<AggregateBy>)> {
        let field = match self.field.as_str() {
            "estimate" => AggregateField::Estimate,
            text => {
                let id = text.strip_prefix("number.").ok_or_else(|| {
                    DomainError::validation("Choose estimate or a Number field.")
                        .with_field("field")
                })?;
                AggregateField::Number(record_id("field", id)?)
            }
        };
        let group_by = match self.group_by.as_deref() {
            None => None,
            Some("priority") => Some(AggregateBy::Priority),
            Some("status") => Some(AggregateBy::Status),
            Some(_) => {
                return Err(
                    DomainError::validation("Group by status or priority.").with_field("groupBy")
                );
            }
        };
        Ok((field, group_by))
    }
}

fn stats(input: NumberStats) -> NumberStatsDto {
    NumberStatsDto {
        task_count: input.task_count,
        value_count: input.value_count,
        sum: input.sum,
        average: input.average,
        min: input.min,
        max: input.max,
    }
}

fn group((key, values): (AggregateGroup, NumberStats)) -> AggregateGroupDto {
    match key {
        AggregateGroup::Status(status) => AggregateGroupDto::Status {
            status: tasks::status_dto(status),
            stats: stats(values),
        },
        AggregateGroup::Priority(priority) => AggregateGroupDto::Priority {
            priority: tasks::priority_dto(priority),
            stats: stats(values),
        },
    }
}

/// Summarize all matching top-level tasks, independent of pagination.
/// Unset values count toward taskCount only. With no assigned values the sum
/// is zero and average, min and max are null. Only populated groups appear.
#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/aggregates", tag = "views",
    operation_id = "getViewAggregates",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("viewId" = String, Path, format = "uuid"), AggregateQuery),
    responses(
        (status = 200, description = "Numeric aggregates for the full filtered view", body = DetailsResponse<ViewAggregatesDto>, headers(("X-View-Revision" = String))),
        (status = 400, description = "Invalid field, grouping or filter", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 422, description = "Aggregate timed out or exceeded the numeric range", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    ids: ViewIds,
    CanView(access): CanView,
    query: Result<Query<AggregateQuery>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(query) = query.map_err(|_| {
        DomainError::validation("Choose one field and optional groupBy and filter parameters.")
    })?;
    let (field, group_by) = query.selection()?;
    let today = Offset::UTC
        .to_datetime(milestones_core::clock::now())
        .date();
    let filter = ViewFilter::parse(query.filter.as_deref(), today, access.actor)?;
    let (revision, results) = state
        .views
        .aggregates(
            access.owner,
            ids.project_id,
            ids.view_id,
            filter,
            field,
            group_by,
        )
        .await?;
    let data = ViewAggregatesDto {
        overall: stats(results.overall),
        groups: results.groups.into_iter().map(group).collect(),
    };
    Ok((
        [(VIEW_REVISION_HEADER, revision.to_string())],
        Json(DetailsResponse { data }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_and_group_selection_is_strict() -> DomainResult<()> {
        let mut query = AggregateQuery {
            field: "estimate".into(),
            group_by: None,
            filter: None,
        };
        assert_eq!(query.selection()?, (AggregateField::Estimate, None));
        let field = milestones_core::clock::identifier();
        query.field = format!("number.{field}");
        query.group_by = Some("status".into());
        assert_eq!(
            query.selection()?,
            (AggregateField::Number(field), Some(AggregateBy::Status))
        );
        query.group_by = Some("status,priority".into());
        assert!(query.selection().is_err());
        query.group_by = Some("priority".into());
        for name in [
            "number.",
            "estimate:>3",
            "estimate,estimate",
            "trackedMinutes",
        ] {
            query.field = name.into();
            assert!(query.selection().is_err());
        }
        Ok(())
    }
}
