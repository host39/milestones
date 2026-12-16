use uuid::Uuid;

use crate::{DomainError, DomainResult, Edit, Project, Record, Subtask, Task, WorkParent};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LabelScope {
    Shared,
    Project(Uuid),
}

#[derive(Debug)]
pub struct Label {
    record: Record,
    scope: LabelScope,
    name: String,
    color: [u8; 3],
    description: String,
}

impl Label {
    pub fn new(
        record: Record,
        project: Option<&Project>,
        name: &str,
        color: [u8; 3],
        description: String,
    ) -> DomainResult<Self> {
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(DomainError::validation("Enter a valid label name.").with_field("name"));
        }
        let scope = if let Some(project) = project {
            project.record().require_live(record.owner())?;
            LabelScope::Project(project.id())
        } else {
            LabelScope::Shared
        };
        Ok(Self {
            record,
            scope,
            name: name.to_owned(),
            color,
            description,
        })
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    pub fn scope(&self) -> LabelScope {
        self.scope
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn color(&self) -> [u8; 3] {
        self.color
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn require_project(&self, project: &Project) -> DomainResult<()> {
        self.record.require_live(project.record().owner())?;
        project.record().require_live(self.record.owner())?;
        if let LabelScope::Project(id) = self.scope
            && id != project.id()
        {
            return Err(DomainError::business_rule(
                "The label is scoped to a different project.",
                "LABEL_SCOPE",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachmentTarget {
    Task(Uuid),
    Subtask(Uuid),
}

/// The complete owner-relative path to one task or leaf subtask.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttachmentScope {
    pub parent: WorkParent,
    pub item_id: Uuid,
}

impl AttachmentScope {
    pub fn target(self) -> AttachmentTarget {
        match self.parent {
            WorkParent::Project(_) => AttachmentTarget::Task(self.item_id),
            WorkParent::Task { .. } => AttachmentTarget::Subtask(self.item_id),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttachmentFields {
    pub file_name: String,
    pub media_type: String,
    pub byte_size: u64,
}

/// File metadata only. Storage addresses uploaded bytes by attachment identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attachment {
    record: Record,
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
        mut fields: AttachmentFields,
    ) -> DomainResult<Self> {
        let file_name = &fields.file_name;
        if matches!(file_name.trim(), "" | "." | "..")
            || file_name.contains(['/', '\\', ':'])
            || file_name.chars().any(char::is_control)
        {
            return Err(DomainError::validation("Enter a file name without a path.")
                .with_field("file_name"));
        }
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
            target,
            fields,
        })
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn update(&mut self, edit: Edit, fields: AttachmentFields) -> DomainResult<()> {
        let mut next = Self::restore(self.record, self.target, fields)?;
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

    pub fn target(&self) -> AttachmentTarget {
        self.target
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
        let target = AttachmentTarget::Task(Uuid::now_v7());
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
