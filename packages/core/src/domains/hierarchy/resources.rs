use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domains::hierarchy::entities::validate_text;
use crate::{
    AppLinks, DomainError, DomainResult, Edit, LinkApp, Project, Record, Subtask, Task, WorkParent,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum LabelScope {
    Shared,
    Project(Uuid),
}

impl LabelScope {
    pub fn project_id(self) -> Option<Uuid> {
        match self {
            Self::Shared => None,
            Self::Project(id) => Some(id),
        }
    }

    pub fn require_project(self, project_id: Uuid) -> DomainResult<()> {
        if let Self::Project(id) = self
            && id != project_id
        {
            return Err(DomainError::business_rule(
                "The label is scoped to a different project.",
                "LABEL_SCOPE",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct LabelFields {
    pub name: String,
    pub color: [u8; 3],
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Label {
    record: Record,
    scope: LabelScope,
    fields: LabelFields,
    links: AppLinks,
}

impl Label {
    pub fn new(
        record: Record,
        project: Option<&Project>,
        name: &str,
        color: [u8; 3],
        description: String,
    ) -> DomainResult<Self> {
        let scope = if let Some(project) = project {
            project.record().require_live(record.owner())?;
            LabelScope::Project(project.id())
        } else {
            LabelScope::Shared
        };
        Self::restore(
            record,
            scope,
            LabelFields {
                name: name.into(),
                color,
                description,
            },
        )
    }

    pub fn restore(record: Record, scope: LabelScope, fields: LabelFields) -> DomainResult<Self> {
        Self::restore_with_links(record, scope, fields, AppLinks::default())
    }

    pub fn restore_with_links(
        record: Record,
        scope: LabelScope,
        mut fields: LabelFields,
        links: AppLinks,
    ) -> DomainResult<Self> {
        validate_label_links(&links)?;
        if fields.name.trim().is_empty() || fields.name.chars().any(char::is_control) {
            return Err(DomainError::validation("Enter a valid label name.").with_field("name"));
        }
        validate_text("description", &fields.description)?;
        fields.name = fields.name.trim().to_owned();
        Ok(Self {
            record,
            scope,
            fields,
            links,
        })
    }

    pub fn change_link(&mut self, edit: Edit, change: crate::LinkChange) -> DomainResult<()> {
        let (record, links) = self.links.clone().apply(self.record, edit, change)?;
        validate_label_links(&links)?;
        self.record = record;
        self.links = links;
        Ok(())
    }

    /// Scope is immutable. Sharing a local label requires creating a separate label.
    pub fn update(&mut self, edit: Edit, fields: LabelFields) -> DomainResult<()> {
        let mut next =
            Self::restore_with_links(self.record, self.scope, fields, self.links.clone())?;
        next.record = self.record.checked(edit, *self != next)?;
        *self = next;
        Ok(())
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
    }

    pub fn scope(&self) -> LabelScope {
        self.scope
    }

    pub fn name(&self) -> &str {
        &self.fields.name
    }

    pub fn color(&self) -> [u8; 3] {
        self.fields.color
    }

    pub fn description(&self) -> &str {
        &self.fields.description
    }

    pub fn links(&self) -> &AppLinks {
        &self.links
    }

    pub fn require_project(&self, project: &Project) -> DomainResult<()> {
        self.record.require_live(project.record().owner())?;
        project.record().require_live(self.record.owner())?;
        self.scope.require_project(project.id())
    }
}

pub fn validate_label_links(links: &AppLinks) -> DomainResult<()> {
    for (index, link) in links.as_slice().iter().enumerate() {
        if link.app() != LinkApp::Taskies
            || links.as_slice()[..index]
                .iter()
                .any(|other| other.server() == link.server())
        {
            return Err(
                DomainError::validation("Use one Taskies label link per server.")
                    .with_field("links"),
            );
        }
    }
    Ok(())
}

/// An assignment has its own version and identity. Reapplying a removed label
/// creates a new assignment and retains the previous tombstone for sync.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LabelAssignment {
    record: Record,
    scope: WorkScope,
    label_id: Uuid,
}

impl LabelAssignment {
    pub fn new(record: Record, scope: WorkScope, label_id: Uuid) -> Self {
        Self {
            record,
            scope,
            label_id,
        }
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
    }

    pub fn scope(&self) -> WorkScope {
        self.scope
    }

    pub fn label_id(&self) -> Uuid {
        self.label_id
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum AttachmentTarget {
    Goal(Uuid),
    Task(Uuid),
    Subtask(Uuid),
}

/// The complete owner-relative path to one task or leaf subtask.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkScope {
    pub parent: WorkParent,
    pub item_id: Uuid,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachmentScope {
    Goal(Uuid),
    Work(WorkScope),
}

impl From<WorkScope> for AttachmentScope {
    fn from(work: WorkScope) -> Self {
        Self::Work(work)
    }
}

impl AttachmentScope {
    pub fn target(self) -> AttachmentTarget {
        match self {
            Self::Goal(id) => AttachmentTarget::Goal(id),
            Self::Work(work) => match work.parent {
                WorkParent::Project(_) => AttachmentTarget::Task(work.item_id),
                WorkParent::Task { .. } => AttachmentTarget::Subtask(work.item_id),
            },
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AttachmentFields {
    pub file_name: String,
    pub media_type: String,
    pub byte_size: u64,
}

/// A logical attachment and its current immutable file. Only the logical ID is portable.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Attachment {
    record: Record,
    file_id: Uuid,
    target: AttachmentTarget,
    fields: AttachmentFields,
}

impl Attachment {
    pub fn for_task(
        record: Record,
        task: &Task,
        file_name: &str,
        media_type: &str,
        byte_size: u64,
    ) -> DomainResult<Self> {
        task.record().require_live(record.owner())?;
        Self::new(
            record,
            AttachmentTarget::Task(task.id()),
            file_name,
            media_type,
            byte_size,
        )
    }

    pub fn for_subtask(
        record: Record,
        subtask: &Subtask,
        file_name: &str,
        media_type: &str,
        byte_size: u64,
    ) -> DomainResult<Self> {
        subtask.record().require_live(record.owner())?;
        Self::new(
            record,
            AttachmentTarget::Subtask(subtask.id()),
            file_name,
            media_type,
            byte_size,
        )
    }

    fn new(
        record: Record,
        target: AttachmentTarget,
        file_name: &str,
        media_type: &str,
        byte_size: u64,
    ) -> DomainResult<Self> {
        Self::restore(
            record,
            target,
            AttachmentFields {
                file_name: file_name.to_owned(),
                media_type: media_type.to_owned(),
                byte_size,
            },
        )
    }

    pub fn restore(
        record: Record,
        target: AttachmentTarget,
        fields: AttachmentFields,
    ) -> DomainResult<Self> {
        Self::restore_stored(record, target, fields, record.id())
    }

    pub fn restore_stored(
        record: Record,
        target: AttachmentTarget,
        mut fields: AttachmentFields,
        file_id: Uuid,
    ) -> DomainResult<Self> {
        Self::validate_name(&fields.file_name)?;
        if fields.media_type.trim().is_empty() || fields.media_type.chars().any(char::is_control) {
            return Err(
                DomainError::validation("Enter a declared media type.").with_field("media_type")
            );
        }
        if i64::try_from(fields.byte_size).is_err() {
            return Err(
                DomainError::validation("The byte count exceeds the storage range.")
                    .with_field("byte_size"),
            );
        }
        fields.media_type = fields.media_type.trim().to_owned();
        Ok(Self {
            record,
            file_id,
            target,
            fields,
        })
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn file_id(&self) -> Uuid {
        self.file_id
    }

    pub fn update(&mut self, edit: Edit, fields: AttachmentFields) -> DomainResult<()> {
        let mut next = Self::restore_stored(self.record, self.target, fields, self.file_id)?;
        next.record = self.record.checked(edit, *self != next)?;
        *self = next;
        Ok(())
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
    }

    pub fn target(&self) -> AttachmentTarget {
        self.target
    }

    pub fn validate_upload_name(name: &str) -> DomainResult<()> {
        Self::validate_name(name)?;
        let bidi = |c| matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if name.len() > 255 || name.chars().any(bidi) {
            return Err(DomainError::validation(
                "Enter a file name of up to 255 bytes without directional controls.",
            ));
        }
        Ok(())
    }

    pub fn validate_name(file_name: &str) -> DomainResult<()> {
        if matches!(file_name.trim(), "" | "." | "..")
            || file_name.contains(['/', '\\', ':'])
            || file_name.chars().any(char::is_control)
        {
            return Err(DomainError::validation("Enter a file name without a path.")
                .with_field("file_name"));
        }
        Ok(())
    }

    /// The original display name, never a storage path.
    pub fn file_name(&self) -> &str {
        &self.fields.file_name
    }

    /// A declaration supplied with the upload. This says nothing about the contents.
    pub fn media_type(&self) -> &str {
        &self.fields.media_type
    }

    pub fn byte_size(&self) -> u64 {
        self.fields.byte_size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::Timestamp;

    #[test]
    fn label_edits_keep_scope_and_link_lifecycle_independent() -> DomainResult<()> {
        let record = Record::sample();
        let project = crate::clock::identifier();
        let scope = LabelScope::Project(project);
        let fields = LabelFields {
            name: "Health".into(),
            color: [0, 255, 0],
            description: String::new(),
        };
        let mut label = Label::restore(record, scope, fields.clone())?;
        let original = label.clone();
        for invalid in [
            LabelFields {
                name: "Exercise\n".into(),
                ..fields.clone()
            },
            LabelFields {
                description: "Invalid\0".into(),
                ..fields.clone()
            },
        ] {
            assert!(label.update(record.edit(), invalid).is_err());
            assert_eq!(label, original);
        }
        label.update(
            record.edit(),
            LabelFields {
                name: " Health ".into(),
                ..fields.clone()
            },
        )?;
        assert_eq!(label, original);
        label.update(
            record.edit(),
            LabelFields {
                name: "Exercise".into(),
                ..fields
            },
        )?;
        assert_eq!(label.scope(), scope);
        assert_eq!(label.record().revision(), 2);
        let target = WorkScope {
            parent: WorkParent::Project(project),
            item_id: crate::clock::identifier(),
        };
        let mut link = LabelAssignment::new(Record::sample(), target, label.id());
        link.delete(link.record().edit())?;
        assert!(link.record().is_deleted());
        assert!(!label.record().is_deleted());
        Ok(())
    }

    #[test]
    fn labels_are_shared_within_an_owner_or_scoped_to_one_live_project() -> DomainResult<()> {
        let record = Record::sample();
        let own_project = Project::new(Record::sample(), "Physical Health", None)?;
        let mut other_project = Project::new(Record::sample(), "Mental Health", None)?;
        let foreign = Record::new(Uuid::from_u128(2), None, Timestamp::UNIX_EPOCH)?;
        let foreign_project = Project::new(foreign, "Foreign project", None)?;
        let shared = Label::new(record, None, " Health ", [10, 20, 30], "Wellbeing".into())?;
        let scoped = Label::new(
            Record::sample(),
            Some(&own_project),
            "Exercise",
            [4; 3],
            String::new(),
        )?;

        assert_eq!(shared.record(), &record);
        assert_eq!(shared.scope(), LabelScope::Shared);
        assert_eq!(shared.name(), "Health");
        assert_eq!(shared.color(), [10, 20, 30]);
        assert_eq!(shared.description(), "Wellbeing");
        assert_eq!(scoped.scope(), LabelScope::Project(own_project.id()));
        shared.require_project(&own_project)?;
        shared.require_project(&other_project)?;
        scoped.require_project(&own_project)?;
        assert_eq!(
            scoped.require_project(&other_project).unwrap_err().code(),
            "LABEL_SCOPE"
        );
        assert_eq!(
            shared.require_project(&foreign_project).unwrap_err().code(),
            "FORBIDDEN"
        );
        assert_eq!(
            Label::new(
                Record::sample(),
                Some(&foreign_project),
                "Exercise",
                [4; 3],
                String::new()
            )
            .unwrap_err()
            .code(),
            "FORBIDDEN"
        );
        assert!(Label::new(Record::sample(), None, " ", [4; 3], String::new()).is_err());

        other_project.delete(other_project.record().edit())?;
        assert_eq!(
            shared.require_project(&other_project).unwrap_err().code(),
            "RECORD_DELETED"
        );
        assert_eq!(
            Label::new(
                Record::sample(),
                Some(&other_project),
                "Exercise",
                [4; 3],
                String::new()
            )
            .unwrap_err()
            .code(),
            "RECORD_DELETED"
        );
        Ok(())
    }

    #[test]
    fn attachment_edits_preserve_target_and_validate_all_metadata() -> DomainResult<()> {
        let target = AttachmentTarget::Task(crate::clock::identifier());
        let record = Record::sample();
        let fields = AttachmentFields {
            file_name: "notes.txt".into(),
            media_type: "text/plain".into(),
            byte_size: i64::MAX as u64,
        };
        let mut item = Attachment::restore(record, target, fields.clone())?;
        let before = item.clone();
        for invalid in [
            AttachmentFields {
                byte_size: i64::MAX as u64 + 1,
                ..fields.clone()
            },
            AttachmentFields {
                media_type: "text/plain\r".into(),
                ..fields.clone()
            },
            AttachmentFields {
                file_name: "../notes.txt".into(),
                ..fields.clone()
            },
        ] {
            assert!(item.update(record.edit(), invalid).is_err());
            assert_eq!(item, before);
        }
        item.update(
            record.edit(),
            AttachmentFields {
                media_type: " text/plain ".into(),
                ..fields.clone()
            },
        )?;
        assert_eq!(item, before);
        item.update(
            record.edit(),
            AttachmentFields {
                byte_size: 0,
                ..fields.clone()
            },
        )?;
        assert_eq!(item.target(), target);
        assert_eq!(item.record().revision(), 2);
        assert!(item.update(record.edit(), fields).is_err());
        Ok(())
    }

    #[test]
    fn attachments_keep_metadata_for_tasks_and_subtasks() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Exercise", None)?;
        let task_id = project.add_task(project.record().edit(), None, "Run")?;
        let subtask_id =
            project.add_subtask(project.tasks()[0].record().edit(), None, "Warm up")?;
        let task = &project.tasks()[0];
        let step = &task.subtasks()[0];
        let record = Record::sample();

        let attachment =
            Attachment::for_task(record, task, "Plan 📋.pdf", "application/pdf", 2048)?;
        assert_eq!(attachment.record(), &record);
        assert_eq!(attachment.target(), AttachmentTarget::Task(task_id));
        assert_eq!(attachment.file_name(), "Plan 📋.pdf");
        assert_eq!(attachment.media_type(), "application/pdf");
        assert_eq!(attachment.byte_size(), 2048);

        let empty = Attachment::for_subtask(Record::sample(), step, "notes.txt", "text/plain", 0)?;
        assert_eq!(empty.target(), AttachmentTarget::Subtask(subtask_id));
        assert_eq!(empty.byte_size(), 0);
        Ok(())
    }

    #[test]
    fn attachments_reject_foreign_or_deleted_targets_and_invalid_names() -> DomainResult<()> {
        let mut project = Project::new(Record::sample(), "Exercise", None)?;
        project.add_task(project.record().edit(), None, "Run")?;
        project.add_subtask(project.tasks()[0].record().edit(), None, "Warm up")?;
        let task = &project.tasks()[0];
        let record = Record::sample();
        for name in [
            "",
            "  ",
            ".",
            "..",
            "../notes.txt",
            "a\\b.txt",
            "C:notes.txt",
            "na\0me.txt",
        ] {
            let error = Attachment::for_task(record, task, name, "text/plain", 1).unwrap_err();
            assert!(
                matches!(error, DomainError::Validation { field: Some(field), .. } if field == "file_name")
            );
        }
        assert!(Attachment::for_task(record, task, "notes.txt", "", 1).is_err());
        assert!(Attachment::for_task(record, task, "notes.txt", "text/\nplain", 1).is_err());

        let foreign = Record::new(Uuid::from_u128(2), None, Timestamp::UNIX_EPOCH)?;
        assert_eq!(
            Attachment::for_task(foreign, task, "notes.txt", "text/plain", 1)
                .unwrap_err()
                .code(),
            "FORBIDDEN"
        );
        assert_eq!(
            Attachment::for_subtask(foreign, &task.subtasks()[0], "notes.txt", "text/plain", 1)
                .unwrap_err()
                .code(),
            "FORBIDDEN"
        );

        project.remove_task(task.record().edit())?;
        let task = &project.tasks()[0];
        assert_eq!(
            Attachment::for_task(record, task, "notes.txt", "text/plain", 1)
                .unwrap_err()
                .code(),
            "RECORD_DELETED"
        );
        assert_eq!(
            Attachment::for_subtask(record, &task.subtasks()[0], "notes.txt", "text/plain", 1)
                .unwrap_err()
                .code(),
            "RECORD_DELETED"
        );
        Ok(())
    }
}
