use jiff::Timestamp;
use milestones_contracts::{
    CreateTaskRequest, PatchTaskRequest, PatchTasksRequest, PriorityDto, TaskStatusDto,
};
use milestones_core::{
    DomainError, DomainResult, Estimate, Priority, Schedule, TaskBatch, TaskDetails, TaskStatus,
    WorkFields, WorkPatch,
};
use uuid::Uuid;

use crate::routes::input::{date, record_id, task_revision};

fn priority(value: PriorityDto) -> Priority {
    match value {
        PriorityDto::Low => Priority::Low,
        PriorityDto::Medium => Priority::Medium,
        PriorityDto::High => Priority::High,
        PriorityDto::Urgent => Priority::Urgent,
    }
}

pub fn status(status: TaskStatusDto) -> TaskStatus {
    match status {
        TaskStatusDto::Todo => TaskStatus::Todo,
        TaskStatusDto::InProgress => TaskStatus::InProgress,
        TaskStatusDto::Done => TaskStatus::Done,
    }
}

fn estimate(points: Option<f64>) -> DomainResult<Option<Estimate>> {
    points.map(Estimate::new).transpose()
}

pub fn fields(input: CreateTaskRequest) -> DomainResult<WorkFields> {
    Ok(WorkFields {
        title: input.title,
        order: input.order.unwrap_or_default(),
        details: TaskDetails {
            description: input.description.unwrap_or_default(),
            priority: input.priority.map(priority).unwrap_or_default(),
            schedule: Schedule::new(date("start", input.start)?, date("end", input.end)?)?,
            estimate: estimate(input.estimate)?,
            tracked_minutes: input.tracked_minutes,
        },
    })
}

pub fn changes(input: PatchTaskRequest) -> DomainResult<WorkPatch> {
    if input == PatchTaskRequest::default() {
        return Err(DomainError::validation(
            "Provide at least one field to update.",
        ));
    }
    Ok(WorkPatch {
        title: input.title,
        description: input.description,
        priority: input.priority.map(priority),
        order: input.order,
        estimate: input.estimate.map(estimate).transpose()?,
        tracked_minutes: input.tracked_minutes,
        start: input.start.map(|value| date("start", value)).transpose()?,
        end: input.end.map(|value| date("end", value)).transpose()?,
        status: input.status.map(status),
    })
}

pub fn batch(owner: Uuid, input: PatchTasksRequest) -> DomainResult<TaskBatch> {
    let targets = input
        .items
        .into_iter()
        .map(|item| {
            Ok((
                record_id("id", &item.id)?,
                task_revision("revision", &item.revision)?,
            ))
        })
        .collect::<DomainResult<_>>()?;
    TaskBatch::new(
        owner,
        Timestamp::now(),
        targets,
        input.status.map(status),
        input.priority.map(priority),
    )
}
