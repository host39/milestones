use crate::domains::hierarchy::entities::validate_text;
use crate::{DomainError, DomainResult, Edit, FieldType, ProjectField, Record};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FieldOption {
    pub id: Uuid,
    pub name: String,
    pub color: [u8; 3],
    pub description: String,
}

pub struct OptionInput {
    pub id: Option<Uuid>,
    pub name: String,
    pub color: [u8; 3],
    pub description: String,
}

impl OptionInput {
    fn resolve(self, existing: &HashSet<Uuid>) -> DomainResult<FieldOption> {
        let id = match self.id {
            None => crate::clock::identifier(),
            Some(id) if existing.contains(&id) => id,
            Some(_) => {
                return Err(
                    DomainError::validation("Choose an option from this field.").with_field("id")
                );
            }
        };
        FieldOption::new(id, self.name, self.color, self.description)
    }
}

impl FieldOption {
    pub(super) fn new(
        id: Uuid,
        name: String,
        color: [u8; 3],
        description: String,
    ) -> DomainResult<Self> {
        let option = Self {
            id,
            name: name.trim().to_owned(),
            color,
            description,
        };
        option.validate()?;
        Ok(option)
    }

    pub fn validate(&self) -> DomainResult<()> {
        let name = self.name.as_str();
        if name.trim() != name
            || name.is_empty()
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
        {
            return Err(DomainError::validation(
                "Enter an option name of 1 to 64 printable characters.",
            )
            .with_field("name"));
        }
        validate_text("description", &self.description)?;
        if self.description.chars().count() > 256 {
            return Err(
                DomainError::validation("Use at most 256 characters.").with_field("description")
            );
        }
        Ok(())
    }
}

impl ProjectField {
    pub fn require_options(&self) -> DomainResult<()> {
        if self.field_type() != FieldType::SingleSelect {
            return Err(
                DomainError::validation("Only single-select fields have options.")
                    .with_field("type"),
            );
        }
        Ok(())
    }

    pub fn replace_options(
        &self,
        edit: Edit,
        current: &[FieldOption],
        used: &HashSet<Uuid>,
        input: Vec<OptionInput>,
    ) -> DomainResult<(Record, Vec<FieldOption>)> {
        self.require_options()?;
        self.record().checked(edit, false)?;
        if input.len() > 32 {
            return Err(DomainError::validation("Use at most 32 options.").with_field("options"));
        }
        let existing = current.iter().map(|option| option.id).collect();
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut next = Vec::with_capacity(input.len());
        for request in input {
            let option = request.resolve(&existing)?;
            if !ids.insert(option.id) || !names.insert(option.name.to_lowercase()) {
                return Err(
                    DomainError::validation("Option names and IDs must be unique.")
                        .with_field("options"),
                );
            }
            next.push(option);
        }
        if !used.is_subset(&ids) {
            return Err(DomainError::business_rule(
                "Clear or reassign the tasks using this option before removing it.",
                "OPTION_IN_USE",
            ));
        }
        Ok((
            self.record().checked(edit, current != next.as_slice())?,
            next,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(name: &str) -> OptionInput {
        OptionInput {
            id: None,
            name: name.to_owned(),
            color: [0, 0, 0],
            description: String::new(),
        }
    }

    #[test]
    fn options_are_bounded_unique_and_scoped() -> DomainResult<()> {
        let record = Record::sample();
        let field = ProjectField::restore(
            record,
            crate::clock::identifier(),
            "Team",
            FieldType::SingleSelect,
            None,
            0,
        )?;
        let edit = record.edit();
        let apply = |items| field.replace_options(edit, &[], &HashSet::new(), items);
        for name in ["  ", "x\ny", "\0", &"x".repeat(65)] {
            assert!(apply(vec![choice(name)]).is_err());
        }
        assert!(apply(vec![choice("Blue"), choice(" BLUE ")]).is_err());
        let mut long = choice("Blue");
        long.description = "x".repeat(257);
        assert!(apply(vec![long]).is_err());
        let options = |n: i32| (0..n).map(|i| choice(&i.to_string())).collect();
        assert!(apply(options(33)).is_err());
        let (_, valid) = apply(options(32))?;
        let repeat = |name| OptionInput {
            id: Some(valid[0].id),
            ..choice(name)
        };
        assert!(
            field
                .replace_options(
                    edit,
                    &valid,
                    &HashSet::new(),
                    vec![repeat("A"), repeat("B")]
                )
                .is_err()
        );
        Ok(())
    }
}
