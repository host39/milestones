use crate::{DomainError, DomainResult, Edit, FieldType, ProjectField, Record};
use jiff::{Span, civil::Date};
use uuid::Uuid;

/// Inclusive calendar dates. No instant, clock or time zone participates in the schedule.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Iteration {
    pub id: Uuid,
    pub ordinal: i32,
    pub first_date: Date,
    pub last_date: Date,
    pub duration_days: i32,
    pub name: Option<String>,
}

impl Iteration {
    /// Check an already persisted calendar in ordinal order. Restoring a
    /// calendar must not regenerate its IDs, dates or optional display names.
    pub fn follows(&self, previous: Option<&Self>) -> bool {
        let ordered = match previous {
            Some(item) => {
                item.ordinal.checked_add(1) == Some(self.ordinal)
                    && item.last_date < self.first_date
            }
            None => self.ordinal == 1,
        };
        ordered
            && self.first_date.year() >= 1
            && (1..=366).contains(&self.duration_days)
            && next_date(self.first_date, self.duration_days - 1).ok() == Some(self.last_date)
            && self
                .name
                .as_deref()
                .is_none_or(|name| Self::normalize_name(name).ok() == Some(name))
    }

    pub fn normalize_name(name: &str) -> DomainResult<&str> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err(
                DomainError::validation("Use a name of 1 to 64 printable characters.")
                    .with_field("name"),
            );
        }
        Ok(name)
    }
}

/// Generate a finite batch. A break follows each cycle except the final one.
#[derive(Debug, Clone, Copy)]
pub struct IterationBatch {
    pub first_date: Date,
    pub duration_days: i32,
    pub count: i32,
    pub break_days: i32,
}

fn next_date(date: Date, days: i32) -> DomainResult<Date> {
    date.checked_add(Span::new().days(days)).map_err(|_| {
        DomainError::validation("Iterations must finish by 9999-12-31.").with_field("firstDate")
    })
}

impl IterationBatch {
    fn validate(self) -> DomainResult<()> {
        if self.first_date.year() < 1 {
            return Err(
                DomainError::validation("Choose a date from year 0001.").with_field("firstDate")
            );
        }
        if !(1..=366).contains(&self.duration_days) {
            return Err(DomainError::validation("Use a duration of 1 to 366 days.")
                .with_field("durationDays"));
        }
        if !(1..=52).contains(&self.count) {
            return Err(
                DomainError::validation("Generate 1 to 52 iterations at a time.")
                    .with_field("count"),
            );
        }
        if !(0..=365).contains(&self.break_days) {
            return Err(
                DomainError::validation("Use a break of 0 to 365 days.").with_field("breakDays")
            );
        }
        Ok(())
    }

    fn generate(self, previous: Option<&Iteration>) -> DomainResult<Vec<Iteration>> {
        self.validate()?;
        if previous.is_some_and(|item| item.last_date >= self.first_date) {
            return Err(DomainError::business_rule(
                "Start after the last existing iteration.",
                "ITERATION_OVERLAP",
            ));
        }
        let mut ordinal = previous.map_or(0, |item| item.ordinal);
        let mut first_date = self.first_date;
        let mut result = Vec::new();
        for index in 0..self.count {
            ordinal = ordinal
                .checked_add(1)
                .ok_or_else(|| DomainError::validation("The iteration number is too large."))?;
            let last_date = next_date(first_date, self.duration_days - 1)?;
            result.push(Iteration {
                id: Uuid::now_v7(),
                ordinal,
                first_date,
                last_date,
                duration_days: self.duration_days,
                name: None,
            });
            if index + 1 < self.count {
                first_date = next_date(last_date, self.break_days + 1)?;
            }
        }
        Ok(result)
    }
}

impl ProjectField {
    pub fn require_iterations(&self) -> DomainResult<()> {
        if self.field_type() != FieldType::Iteration {
            return Err(DomainError::validation("Choose an iteration field.").with_field("type"));
        }
        Ok(())
    }

    pub fn rename_iteration(
        &self,
        project: Record,
        edit: Edit,
        iteration: &mut Iteration,
        name: Option<&str>,
    ) -> DomainResult<Record> {
        self.require_iterations()?;
        self.record().checked(edit, false)?;
        let name = name.map(Iteration::normalize_name).transpose()?;
        let changed = iteration.name.as_deref() != name;
        let next = self.record().checked(edit, changed)?;
        if changed {
            project.related(edit)?;
            iteration.name = name.map(str::to_owned);
        }
        Ok(next)
    }

    pub fn append_iterations(
        &self,
        edit: Edit,
        previous: Option<&Iteration>,
        batch: IterationBatch,
    ) -> DomainResult<(Record, Vec<Iteration>)> {
        self.require_iterations()?;
        let next = self.record().checked(edit, true)?;
        Ok((next, batch.generate(previous)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    const BATCH: IterationBatch = IterationBatch {
        first_date: date(2028, 2, 28),
        duration_days: 2,
        count: 2,
        break_days: 1,
    };

    #[test]
    fn calendar_breaks_and_inclusive_ends() -> DomainResult<()> {
        let items = BATCH.generate(None)?;
        assert_eq!(items[0].last_date, date(2028, 2, 29));
        assert_eq!(items[1].first_date, date(2028, 3, 2));
        assert_eq!(items[1].last_date, date(2028, 3, 3));
        assert_ne!(items[0].id, items[1].id);
        let tail = Some(&items[1]);
        let mut next = IterationBatch {
            first_date: items[1].last_date,
            ..BATCH
        };
        assert_eq!(next.generate(tail).unwrap_err().code(), "ITERATION_OVERLAP");
        next.first_date = date(2028, 3, 4);
        assert_eq!(next.generate(tail)?[0].ordinal, 3);
        Ok(())
    }

    #[test]
    fn generation_checks_the_entire_batch_before_returning() -> DomainResult<()> {
        let edge = IterationBatch {
            first_date: date(9999, 12, 31),
            duration_days: 1,
            count: 1,
            ..BATCH
        };
        assert_eq!(edge.generate(None)?[0].last_date, edge.first_date);
        for invalid in [
            IterationBatch { count: 2, ..edge },
            IterationBatch {
                duration_days: 2,
                ..edge
            },
            IterationBatch {
                first_date: date(0, 12, 31),
                ..BATCH
            },
            IterationBatch { count: 0, ..BATCH },
            IterationBatch { count: 53, ..BATCH },
            IterationBatch {
                duration_days: 0,
                ..BATCH
            },
            IterationBatch {
                duration_days: 367,
                ..BATCH
            },
            IterationBatch {
                break_days: -1,
                ..BATCH
            },
            IterationBatch {
                break_days: 366,
                ..BATCH
            },
        ] {
            assert!(invalid.generate(None).is_err());
        }
        Ok(())
    }
}
