use milestones_contracts::{
    CopyProjectRequest, CreateProjectRequest, PatchProjectRequest, ProjectStatusDto,
};
use milestones_core::{
    DomainError, DomainResult, Presentation, ProjectCopy, ProjectFields, ProjectPatch,
    ProjectScope, ProjectStatus, Schedule,
};
use uuid::{Uuid, fmt::Hyphenated};

use crate::input::{date, selectors};

fn link(value: Option<String>) -> DomainResult<Option<Uuid>> {
    value
        .map(|id| {
            id.parse::<Hyphenated>()
                .map(Hyphenated::into_uuid)
                .map_err(|_| DomainError::validation("Enter a valid goal ID.").with_field("goalId"))
        })
        .transpose()
}

pub fn scope(
    goal_id: Option<String>,
    goal_ids: Option<&str>,
    unassigned: bool,
) -> DomainResult<ProjectScope> {
    if goal_ids.is_some() {
        if goal_id.is_some() || unassigned {
            return Err(
                DomainError::validation("Choose only one goal filter.").with_field("goalIds")
            );
        }
        return Ok(ProjectScope::Goals(selectors("goalIds", goal_ids)?));
    }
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

pub fn copied(source: Uuid, input: CopyProjectRequest) -> DomainResult<ProjectCopy> {
    Ok(ProjectCopy {
        source,
        title: input.title,
        goal_id: link(input.goal_id)?,
        schedule: Schedule::new(date("start", input.start)?, date("end", input.end)?)?,
        tasks: input.include_tasks,
    })
}

pub fn changes(mut input: PatchProjectRequest) -> DomainResult<ProjectPatch> {
    let confirm_sharing = input.confirm_sharing.take().unwrap_or_default();
    if input == PatchProjectRequest::default() {
        return Err(DomainError::validation(
            "Provide at least one field to update.",
        ));
    }
    Ok(ProjectPatch {
        confirm_sharing,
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
