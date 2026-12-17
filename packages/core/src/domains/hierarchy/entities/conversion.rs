use crate::{DomainError, DomainResult, Edit, FieldOption, FieldType, ProjectField, Record};
use std::collections::{BTreeMap, HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;
use uuid::{Uuid, Variant, Version};

// One captured UUID and revision takes at least 60 JSON bytes in the 64 KiB request.
// Reading retained rows under lock is also bounded to 16 MiB of source text (4096 scalars each).
pub const MAX_CONVERSION_VALUES: usize = 1024;

pub struct CapturedTasks(HashMap<Uuid, i64>);

pub struct FieldConversion {
    pub options: Vec<(Option<i32>, FieldOption)>,
    pub assignments: Vec<(Uuid, Uuid)>,
    pub live_count: usize,
}

fn too_many() -> DomainError {
    DomainError::business_rule(
        "Conversion supports up to 1,024 stored values, including deleted tasks.",
        "FIELD_CONVERSION_LIMIT",
    )
}

fn stale() -> DomainError {
    DomainError::business_rule(
        "The tasks with values have changed. Reload them before converting.",
        "STALE_REVISION",
    )
}

impl CapturedTasks {
    pub fn new(tasks: Vec<(Uuid, i64)>) -> DomainResult<Self> {
        if tasks.len() > MAX_CONVERSION_VALUES {
            return Err(too_many());
        }
        let mut captured = HashMap::with_capacity(tasks.len());
        for (id, revision) in tasks {
            if id.get_variant() != Variant::RFC4122
                || id.get_version() != Some(Version::SortRand)
                || revision < 1
                || captured.insert(id, revision).is_some()
            {
                return Err(DomainError::validation(
                    "Supply each task once with its UUIDv7 and positive revision.",
                )
                .with_field("tasks"));
            }
        }
        Ok(Self(captured))
    }

    pub fn prepare(
        self,
        field: &mut ProjectField,
        project: Record,
        edit: Edit,
        rows: Vec<(Record, Option<String>)>,
    ) -> DomainResult<Option<FieldConversion>> {
        if field.project_id() != project.id() {
            return Err(DomainError::not_found("Field", edit.id.to_string()));
        }
        field.record().checked(edit, false)?;
        if !matches!(
            field.field_type(),
            FieldType::Text | FieldType::SingleSelect
        ) {
            return Err(DomainError::validation(
                "Only text fields can be converted to single select.",
            )
            .with_field("type"));
        }
        if rows.len() > MAX_CONVERSION_VALUES {
            return Err(too_many());
        }
        let changing = field.field_type() == FieldType::Text;
        let live_count = self.0.len();
        let mut captured = self.0;
        for (task, _) in &rows {
            if !task.is_deleted() {
                let expected_revision = captured.remove(&task.id()).ok_or_else(stale)?;
                task.checked(
                    Edit {
                        id: task.id(),
                        expected_revision,
                        ..edit
                    },
                    changing,
                )?;
            }
        }
        if !captured.is_empty() {
            return Err(stale());
        }
        if !changing {
            return Ok(None);
        }
        project.related(edit)?;
        let mut distinct = BTreeMap::new();
        let mut assignments = Vec::with_capacity(rows.len());
        for (task, text) in rows {
            let text = text.ok_or_else(|| {
                DomainError::internal("fields.conversion.invalid", "missing text")
            })?;
            let option = distinct
                .entry((task.is_deleted(), text))
                .or_insert_with(Uuid::now_v7);
            assignments.push((task.id(), *option));
        }
        let options = choices(distinct)?;
        field.convert_text(edit)?;
        Ok(Some(FieldConversion {
            options,
            assignments,
            live_count,
        }))
    }
}

fn choices(
    distinct: BTreeMap<(bool, String), Uuid>,
) -> DomainResult<Vec<(Option<i32>, FieldOption)>> {
    let mut names = HashSet::new();
    let mut options = Vec::with_capacity(distinct.len());
    let mut ordinal = 0;
    for ((deleted, text), id) in distinct {
        // Identical strings share a choice only within the same visibility group.
        // Never expose a deleted task's text, even if it matches a current selection.
        if text.trim() != text
            || !names.insert((deleted, text.to_lowercase().nfc().collect::<String>()))
        {
            return Err(DomainError::validation(
                "Option names must be distinct and cannot have surrounding whitespace.",
            )
            .with_field("tasks"));
        }
        let choice = FieldOption::new(id, text, [100, 116, 139], String::new())?;
        let order = if deleted {
            None
        } else {
            if ordinal >= 32 {
                return Err(
                    DomainError::validation("Use at most 32 distinct option names.")
                        .with_field("tasks"),
                );
            }
            ordinal += 1;
            Some(ordinal - 1)
        };
        options.push((order, choice));
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[&str]) -> DomainResult<Vec<(Option<i32>, FieldOption)>> {
        choices(
            items
                .iter()
                .map(|text| ((false, (*text).to_owned()), Uuid::now_v7()))
                .collect(),
        )
    }

    #[test]
    fn exact_names_only() -> DomainResult<()> {
        for invalid in ["", " ", " Blue", "Red ", "x\ny", "a\0b", &"x".repeat(65)] {
            assert!(names(&[invalid]).is_err());
        }
        assert!(names(&["Blue", "BLUE"]).is_err());
        assert!(names(&["é", "e\u{301}"]).is_err());
        let options = names(&["🍎", "Blue", "Blue"])?;
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].1.name, "Blue");
        assert_eq!(options[1].1.name, "🍎");
        Ok(())
    }

    #[test]
    fn conversion_bounds_and_duplicate_captures() {
        let labels = |n: i32| {
            (0..n)
                .map(|i| ((false, i.to_string()), Uuid::now_v7()))
                .collect()
        };
        assert!(choices(labels(32)).is_ok());
        assert!(choices(labels(33)).is_err());
        let id = Uuid::now_v7();
        assert!(CapturedTasks::new(vec![(id, 1), (id, 2)]).is_err());
        assert!(CapturedTasks::new(vec![(id, 0)]).is_err());
        assert!(CapturedTasks::new(vec![(id, 1); MAX_CONVERSION_VALUES + 1]).is_err());
    }
}
