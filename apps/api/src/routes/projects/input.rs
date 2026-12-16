use jiff::civil::Date;
use milestones_contracts::{CreateProjectRequest, PatchProjectRequest, ProjectStatusDto};
use milestones_core::{
    DomainError, DomainResult, Presentation, ProjectFields, ProjectPatch, ProjectScope,
    ProjectStatus, Schedule,
};
use uuid::{Uuid, fmt::Hyphenated};

fn link(value: Option<String>) -> DomainResult<Option<Uuid>> {
    value
        .map(|id| {
            id.parse::<Hyphenated>()
                .map(Hyphenated::into_uuid)
                .map_err(|_| DomainError::validation("Enter a valid goal ID.").with_field("goalId"))
        })
        .transpose()
}

pub fn scope(goal_id: Option<String>, unassigned: bool) -> DomainResult<ProjectScope> {
    match (link(goal_id)?, unassigned) {
        (Some(_), true) => Err(DomainError::validation(
            "Choose either a goal or unassigned projects.",
        )
        .with_field("unassigned")),
        (Some(id), false) => Ok(ProjectScope::Goal(id)),
        (None, true) => Ok(ProjectScope::Unassigned),
        (None, false) => Ok(ProjectScope::All),
    }
}

fn date(field: &str, value: Option<String>) -> DomainResult<Option<Date>> {
    value
        .map(|value| {
            // Jiff accepts a datetime as a date. The wire format is exclusively YYYY-MM-DD.
            value
                .parse::<Date>()
                .ok()
                .filter(|day| day.to_string() == value)
                .ok_or_else(|| {
                    DomainError::validation("Enter a valid date in YYYY-MM-DD format.")
                        .with_field(field)
                })
        })
        .transpose()
}

pub fn fields(input: CreateProjectRequest) -> DomainResult<(Option<Uuid>, ProjectFields)> {
    let fields = ProjectFields {
        title: input.title,
        presentation: Presentation {
            description: input.description.unwrap_or_default(),
            icon: input.icon.unwrap_or_default(),
            color: input.color,
        },
        readme: input.readme.unwrap_or_default(),
        schedule: Schedule::new(date("start", input.start)?, date("end", input.end)?)?,
        archived: false,
    };
    Ok((link(input.goal_id)?, fields))
}

pub fn changes(input: PatchProjectRequest) -> DomainResult<ProjectPatch> {
    if input == PatchProjectRequest::default() {
        return Err(DomainError::validation(
            "Provide at least one field to update.",
        ));
    }
    Ok(ProjectPatch {
        goal_id: input.goal_id.map(link).transpose()?,
        title: input.title,
        description: input.description,
        icon: input.icon,
        color: input.color,
        readme: input.readme,
        start: input.start.map(|value| date("start", value)).transpose()?,
        end: input.end.map(|value| date("end", value)).transpose()?,
        archived: input.archived,
        status: input.status.map(|status| match status {
            ProjectStatusDto::Open => ProjectStatus::Open,
            ProjectStatusDto::InProgress => ProjectStatus::InProgress,
            ProjectStatusDto::Completed => ProjectStatus::Completed,
        }),
    })
}
