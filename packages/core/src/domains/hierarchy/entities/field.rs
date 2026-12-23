use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domains::hierarchy::entities::{title, validate_text};
use crate::{DomainError, DomainResult, Edit, MAX_CONVERSION_VALUES, Record};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FieldType {
    Text,
    Number,
    Date,
    SingleSelect,
    Iteration,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum FieldValue {
    Text(String),
    Number(f64),
    Date(Date),
    SingleSelect(Uuid),
    Iteration(Uuid),
}

/// A text value as a view shows it: at most 160 characters.
pub fn cell_text(text: &str) -> String {
    match text.char_indices().nth(160) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// A number as a view shows it, with an exponent when it is very small or large.
pub fn cell_number(number: f64) -> String {
    if number != 0.0 && !(1e-6..1e21).contains(&number.abs()) {
        format!("{number:e}")
    } else {
        number.to_string()
    }
}

impl FieldValue {
    pub fn validate(&self) -> DomainResult<FieldType> {
        match self {
            Self::Iteration(_) => Ok(FieldType::Iteration),
            Self::SingleSelect(_) => Ok(FieldType::SingleSelect),
            Self::Text(text) => {
                validate_text("value", text)?;
                if text.chars().count() > 4096 {
                    return Err(
                        DomainError::validation("Use at most 4096 characters.").with_field("value")
                    );
                }
                Ok(FieldType::Text)
            }
            Self::Number(number) if number.is_finite() => Ok(FieldType::Number),
            Self::Number(_) => {
                Err(DomainError::validation("Enter a finite number.").with_field("value"))
            }
            Self::Date(day) if (1..=9999).contains(&day.year()) => Ok(FieldType::Date),
            Self::Date(_) => Err(
                DomainError::validation("Enter a year between 0001 and 9999.").with_field("value"),
            ),
        }
    }
}

impl FieldType {
    pub fn edit_value(
        self,
        task: Record,
        edit: Edit,
        current: Option<&FieldValue>,
        next: Option<&FieldValue>,
    ) -> DomainResult<Record> {
        task.checked(edit, false)?;
        if let Some(value) = next
            && value.validate()? != self
        {
            return Err(
                DomainError::validation("The value must match the field type.").with_field("type"),
            );
        }
        task.checked(edit, current != next)
    }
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
    Delete { task_count: u64 },
}

#[derive(Debug)]
pub struct FieldImpact {
    pub revision: i64,
    pub task_count: u64,
    pub conversion_tasks: Option<Vec<(Uuid, i64)>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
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

    pub fn can_capture(&self, stored: u64) -> bool {
        self.field_type == FieldType::Text && stored <= MAX_CONVERSION_VALUES as u64
    }

    pub fn apply(
        &mut self,
        project: Record,
        edit: Edit,
        change: FieldChange,
        live_count: Option<u64>,
    ) -> DomainResult<()> {
        if project.id() != self.project_id {
            return Err(DomainError::not_found("Field", edit.id.to_string()));
        }
        self.record.checked(edit, false)?;
        match change {
            FieldChange::Delete { task_count } => {
                if live_count != Some(task_count) {
                    return Err(DomainError::business_rule(
                        "The number of tasks with values changed. Review the field before deleting it.",
                        "STALE_REVISION",
                    ));
                }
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

    /// Goes away with its project. Any other deletion goes through `apply`.
    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }

    pub(super) fn convert_text(&mut self, edit: Edit) -> DomainResult<()> {
        self.record = self.record.checked(edit, true)?;
        self.field_type = FieldType::SingleSelect;
        Ok(())
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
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
    fn conversion_capture_is_bounded_by_stored_values() -> DomainResult<()> {
        let project = Record::sample();
        let field =
            |kind| ProjectField::restore(Record::sample(), project.id(), "Notes", kind, None, 0);
        let text = field(FieldType::Text)?;
        assert!(text.can_capture(0));
        assert!(text.can_capture(1024));
        assert!(!text.can_capture(1025));
        assert!(!field(FieldType::Number)?.can_capture(1));
        Ok(())
    }

    #[test]
    fn scalar_values_have_portable_limits() {
        assert!(FieldValue::Text("🍎".repeat(4096)).validate().is_ok());
        assert!(FieldValue::Text("x".repeat(4097)).validate().is_err());
        assert!(FieldValue::Text("a\0b".into()).validate().is_err());
        for number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(FieldValue::Number(number).validate().is_err());
        }
        assert!(
            FieldValue::Date(jiff::civil::date(0, 1, 1))
                .validate()
                .is_err()
        );
    }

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
