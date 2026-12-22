use serde::{Deserialize, Serialize};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::{DomainError, DomainResult};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum TaskSortField {
    Title,
    Status,
    Priority,
    Start,
    Due,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum SortDirection {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TaskSort {
    pub field: TaskSortField,
    pub direction: SortDirection,
}

/// The empty list restores the view's manual ranks.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ViewSort(Vec<TaskSort>);

impl ViewSort {
    pub fn new(levels: Vec<TaskSort>) -> DomainResult<Self> {
        match levels.as_slice() {
            [] | [_] => Ok(Self(levels)),
            [first, second] if first.field != second.field => Ok(Self(levels)),
            _ => Err(
                DomainError::validation("Choose up to two different sort fields.")
                    .with_field("sort"),
            ),
        }
    }

    pub fn levels(&self) -> &[TaskSort] {
        &self.0
    }

    pub fn is_manual(&self) -> bool {
        self.0.is_empty()
    }
}

/// Compute once when persisting the title. Both databases compare the same
/// UTF-8 bytes, independent of their locale and case conversion rules.
pub fn title_key(title: &str) -> String {
    if title.is_ascii() {
        return title.to_ascii_lowercase();
    }
    let mut key = String::with_capacity(title.len());
    let mut latin = false;
    for letter in title.chars().flat_map(char::to_lowercase).nfd() {
        if is_combining_mark(letter) {
            if !latin {
                key.push(letter);
            }
            continue;
        }
        latin = letter.is_ascii_lowercase() || matches!(letter, '\u{00df}'..='\u{024f}');
        // Letters that do not decompose to a base letter plus an accent.
        match letter {
            'æ' => key.push_str("ae"),
            'œ' => key.push_str("oe"),
            'ß' => key.push_str("ss"),
            'þ' => key.push_str("th"),
            'ð' | 'đ' => key.push('d'),
            'ħ' => key.push('h'),
            'ı' => key.push('i'),
            'ł' | 'ŀ' => key.push('l'),
            'ø' => key.push('o'),
            'ŧ' => key.push('t'),
            _ => key.push(letter),
        }
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::SortDirection;

    #[test]
    fn folded_titles_preserve_non_latin_marks() {
        assert_eq!(title_key("ÉCOLE"), title_key("E\u{301}cole"));
        assert_eq!(title_key("À Æ Ø Ł ß Œ"), "a ae o l ss oe");
        assert_eq!(title_key("TASK 2"), "task 2");
        assert_ne!(title_key("का"), title_key("क"));
    }

    #[test]
    fn sort_fields_must_be_distinct_and_bounded() {
        let level = |field| TaskSort {
            field,
            direction: SortDirection::Asc,
        };
        let due = level(TaskSortField::Due);
        let start = level(TaskSortField::Start);
        assert!(ViewSort::new(vec![due, start]).is_ok());
        assert!(
            ViewSort::new(vec![
                due,
                TaskSort {
                    direction: SortDirection::Desc,
                    ..due
                }
            ])
            .is_err()
        );
        assert!(ViewSort::new(vec![due, start, level(TaskSortField::Title)]).is_err());
    }
}
