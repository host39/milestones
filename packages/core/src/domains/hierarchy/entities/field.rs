use uuid::Uuid;

use crate::domains::hierarchy::entities::{title, validate_text};
use crate::{DomainError, DomainResult, Edit, Record};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FieldType {
    Text,
    Number,
    Date,
}

pub struct NewField {
    pub title: String,
    pub field_type: FieldType,
    pub unit: Option<String>,
    pub order: Option<u32>,
}

#[derive(Default, Eq, PartialEq)]
pub struct FieldPatch {
    pub title: Option<String>,
    pub unit: Option<Option<String>>,
    pub order: Option<u32>,
}

pub enum FieldChange {
    Update(FieldPatch),
    Delete,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectField {
    record: Record,
    project_id: Uuid,
    title: String,
    field_type: FieldType,
    unit: Option<String>,
    order: u32,
}

fn require_unit(field_type: FieldType) -> DomainResult<()> {
    if field_type != FieldType::Number {
        return Err(DomainError::validation("Only number fields accept a unit.").with_field("unit"));
    }
    Ok(())
}

impl ProjectField {
    pub fn restore(
        record: Record,
        project_id: Uuid,
        name: &str,
        field_type: FieldType,
        unit: Option<&str>,
        order: u32,
    ) -> DomainResult<Self> {
        validate_text("title", name)?;
        let unit = unit
            .map(|value| {
                require_unit(field_type)?;
                let value = value.trim();
                if value.is_empty()
                    || value.chars().count() > 16
                    || value.chars().any(char::is_control)
                {
                    return Err(DomainError::validation(
                        "Use a unit of 1 to 16 printable characters.",
                    )
                    .with_field("unit"));
                }
                Ok(value.to_owned())
            })
            .transpose()?;
        Ok(Self {
            record,
            project_id,
            title: title(name)?,
            field_type,
            unit,
            order,
        })
    }

    pub fn require_edit(project: Record, owner: Uuid, archived: bool) -> DomainResult<()> {
        project.require_live(owner)?;
        if archived {
            return Err(DomainError::business_rule(
                "Restore this project before editing fields.",
                "PROJECT_ARCHIVED",
            ));
        }
        Ok(())
    }

    pub fn create(
        project: Record,
        edit: Edit,
        input: NewField,
        count: i64,
        last: Option<u32>,
    ) -> DomainResult<Self> {
        project.checked(edit, true)?;
        if count >= 100 {
            return Err(DomainError::business_rule(
                "A project can have at most 100 custom fields.",
                "FIELD_LIMIT",
            ));
        }
        let order = match (input.order, last) {
            (Some(order), _) => order,
            (None, None) => 0,
            (None, Some(value)) => value.checked_add(1).ok_or_else(|| {
                DomainError::business_rule("Choose an explicit field order.", "FIELD_ORDER_LIMIT")
            })?,
        };
        Self::restore(
            Record::new(edit.owner, None, edit.at)?,
            project.id(),
            &input.title,
            input.field_type,
            input.unit.as_deref(),
            order,
        )
    }

    pub fn apply(&mut self, project: Record, edit: Edit, change: FieldChange) -> DomainResult<()> {
        if project.id() != self.project_id {
            return Err(DomainError::not_found("Field", edit.id.to_string()));
        }
        self.record.checked(edit, false)?;
        match change {
            FieldChange::Delete => {
                project.related(edit)?;
                self.record.delete(edit, std::iter::empty())
            }
            FieldChange::Update(patch) => {
                if patch == FieldPatch::default() {
                    return Err(DomainError::validation(
                        "Provide at least one field to update.",
                    ));
                }
                let unit = match &patch.unit {
                    Some(value) => {
                        require_unit(self.field_type)?;
                        value.as_deref()
                    }
                    None => self.unit.as_deref(),
                };
                let mut next = Self::restore(
                    self.record,
                    self.project_id,
                    patch.title.as_deref().unwrap_or(&self.title),
                    self.field_type,
                    unit,
                    patch.order.unwrap_or(self.order),
                )?;
                next.record = self.record.checked(edit, *self != next)?;
                *self = next;
                Ok(())
            }
        }
    }

    pub fn record(&self) -> &Record {
        &self.record
    }
    pub fn id(&self) -> Uuid {
        self.record.id()
    }
    pub fn project_id(&self) -> Uuid {
        self.project_id
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn field_type(&self) -> FieldType {
        self.field_type
    }
    pub fn unit(&self) -> Option<&str> {
        self.unit.as_deref()
    }
    pub fn order(&self) -> u32 {
        self.order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_limits_are_checked_before_creation() {
        let parent = Record::sample();
        let input = || NewField {
            title: "Weight".into(),
            field_type: FieldType::Number,
            unit: Some("kg".into()),
            order: None,
        };
        assert!(ProjectField::create(parent, parent.edit(), input(), 99, None).is_ok());
        assert_eq!(
            ProjectField::create(parent, parent.edit(), input(), 100, None)
                .unwrap_err()
                .code(),
            "FIELD_LIMIT"
        );
        assert_eq!(
            ProjectField::create(parent, parent.edit(), input(), 1, Some(u32::MAX))
                .unwrap_err()
                .code(),
            "FIELD_ORDER_LIMIT"
        );
        for value in ["", "   ", "one\ntwo", "a\0b", "12345678901234567"] {
            assert!(
                ProjectField::restore(
                    Record::sample(),
                    parent.id(),
                    "Weight",
                    FieldType::Number,
                    Some(value),
                    0
                )
                .is_err()
            );
        }
        for kind in [FieldType::Text, FieldType::Date] {
            assert!(
                ProjectField::restore(Record::sample(), parent.id(), "Note", kind, Some("kg"), 0)
                    .is_err()
            );
        }
    }
}
