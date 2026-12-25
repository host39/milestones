use milestones_core::domains::taskies::LinkedTask;
use milestones_core::{
    Attachment, Dependency, DependencyId, FieldOption, FieldType, FieldValue, Goal, Iteration,
    Label, LabelAssignment, ProjectField, ProjectHeader, ProjectView, SearchHit, SearchTarget,
    TaskComment, WorkHeader, WorkParent,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::args::{Layout, ProjectState, Status, Urgency};

fn merge(mut base: Value, more: Value) -> Value {
    if let (Value::Object(base), Value::Object(more)) = (&mut base, more) {
        base.extend(more);
    }
    base
}

pub(crate) fn goal(goal: &Goal) -> Value {
    json!({"id": goal.id(), "title": goal.title(), "order": goal.order(), "revision": goal.record().revision()})
}

pub(crate) fn goal_details(item: &Goal) -> Value {
    merge(
        goal(item),
        json!({"description": item.presentation().description}),
    )
}

pub(crate) fn project(project: &ProjectHeader) -> Value {
    let fields = project.fields();
    json!({
        "id": project.id(),
        "title": fields.title,
        "status": ProjectState::from(project.status()),
        "goalId": project.goal_id(),
        "start": fields.schedule.start(),
        "end": fields.schedule.end(),
        "archived": fields.archived,
        "revision": project.record().revision(),
    })
}

pub(crate) fn project_details(item: &ProjectHeader) -> Value {
    let fields = item.fields();
    merge(
        project(item),
        json!({"description": fields.presentation.description, "readme": fields.readme}),
    )
}

pub(crate) fn task(parent: WorkParent, task: &WorkHeader) -> Value {
    let details = &task.fields().details;
    json!({
        "id": task.id(),
        "projectId": parent.project_id(),
        "parentTaskId": parent.task_id(),
        "order": task.fields().order,
        "title": task.fields().title,
        "status": Status::from(task.status()),
        "priority": Urgency::from(details.priority),
        "start": details.schedule.start(),
        "end": details.schedule.end(),
        "revision": task.record().revision(),
    })
}

pub(crate) fn task_details(parent: WorkParent, item: &WorkHeader) -> Value {
    let details = &item.fields().details;
    merge(
        task(parent, item),
        json!({
            "description": details.description,
            "estimate": details.estimate.map(|estimate| estimate.points()),
            "trackedMinutes": details.tracked_minutes,
            "createdAt": item.record().created_at(),
            "updatedAt": item.record().updated_at(),
        }),
    )
}

pub(crate) fn hit(hit: &SearchHit) -> Value {
    let (kind, project) = match hit.target {
        SearchTarget::Goal => ("goal", None),
        SearchTarget::Project => ("project", None),
        SearchTarget::Task { project_id } => ("task", Some(project_id)),
    };
    json!({"kind": kind, "id": hit.id, "projectId": project, "title": hit.title, "revision": hit.revision})
}

pub(crate) fn item(item: DependencyId) -> Value {
    match item {
        DependencyId::Project(id) => json!({"projectId": id}),
        DependencyId::Task(id) | DependencyId::Subtask(id) => json!({"taskId": id}),
    }
}

pub(crate) fn dependency(dependency: &Dependency) -> Value {
    json!({
        "id": dependency.id(),
        "blocker": item(dependency.blocker()),
        "blocked": item(dependency.blocked()),
        "revision": dependency.record().revision(),
    })
}

pub(crate) fn field(field: &ProjectField, options: Option<&[FieldOption]>) -> Value {
    let options = options.map(|options| {
        options
            .iter()
            .map(|option| json!({"id": option.id, "name": option.name, "description": option.description}))
            .collect::<Vec<_>>()
    });
    json!({
        "id": field.id(),
        "title": field.title(),
        "type": match field.field_type() {
            FieldType::Text => "text",
            FieldType::Number => "number",
            FieldType::Date => "date",
            FieldType::SingleSelect => "singleSelect",
            FieldType::Iteration => "iteration",
        },
        "unit": field.unit(),
        "options": options,
        "revision": field.record().revision(),
    })
}

pub(crate) fn iteration(iteration: &Iteration) -> Value {
    json!({
        "id": iteration.id,
        "name": iteration.name,
        "number": iteration.ordinal,
        "start": iteration.first_date,
        "end": iteration.last_date,
    })
}

pub(crate) fn field_value(value: &FieldValue) -> Value {
    match value {
        FieldValue::Text(text) => json!(text),
        FieldValue::Number(number) => json!(number),
        FieldValue::Date(date) => json!(date),
        FieldValue::SingleSelect(id) | FieldValue::Iteration(id) => json!(id),
    }
}

pub(crate) fn view(view: &ProjectView) -> Value {
    json!({
        "id": view.id(),
        "projectId": view.project_id(),
        "title": view.title(),
        "layout": Layout::from(view.layout()),
        "filter": view.filter(),
        "revision": view.record().revision(),
    })
}

pub(crate) fn label(label: &Label) -> Value {
    json!({
        "id": label.id(),
        "projectId": label.scope().project_id(),
        "name": label.name(),
        "color": label.color(),
        "description": label.description(),
        "revision": label.record().revision(),
    })
}

pub(crate) fn assignment(assignment: &LabelAssignment) -> Value {
    json!({
        "id": assignment.id(),
        "labelId": assignment.label_id(),
        "revision": assignment.record().revision(),
    })
}

pub(crate) fn comment(comment: &TaskComment, author: Option<&str>, owner: Uuid) -> Value {
    json!({
        "id": comment.id,
        "authorId": comment.author,
        "authorName": author,
        "authorIsOwner": comment.author == owner,
        "body": comment.body,
        "createdAt": comment.created_at,
    })
}

pub(crate) fn linked(linked: &LinkedTask) -> Value {
    json!({
        "taskId": linked.task,
        "parentTaskId": linked.parent,
        "title": linked.title,
        "revision": linked.revision,
        "server": linked.server,
        "id": linked.remote,
        "lastChangeAt": linked.accepted_at,
    })
}

pub(crate) fn attachment(attachment: &Attachment) -> Value {
    json!({
        "id": attachment.id(),
        "fileName": attachment.file_name(),
        "mediaType": attachment.media_type(),
        "byteSize": attachment.byte_size(),
    })
}
