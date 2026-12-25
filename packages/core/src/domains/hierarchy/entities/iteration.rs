use crate::{DomainError, DomainResult, Edit, FieldType, ProjectField, Record};
use jiff::{Span, civil::Date, tz::Offset};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Inclusive calendar dates. No instant, clock or time zone participates in the schedule.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Iteration {
    pub id: Uuid,
    pub ordinal: i32,
    pub first_date: Date,
    pub last_date: Date,
    pub duration_days: i32,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct IterationProgress {
    pub field_id: Uuid,
    pub field_title: String,
    pub iteration: Iteration,
    pub planned: u64,
    pub done: u64,
}

impl Iteration {
    /// Its name, or its number while it has none.
    pub fn label(name: Option<&str>, ordinal: i32) -> String {
        name.map_or_else(|| format!("Iteration {ordinal}"), str::to_owned)
    }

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

    fn resized_end(
        &self,
        duration_days: i32,
        today: Date,
        next_start: Option<Date>,
    ) -> DomainResult<Date> {
        validate_duration(duration_days)?;
        if self.last_date < today {
            return Err(DomainError::business_rule(
                "Completed iterations keep their dates.",
                "ITERATION_COMPLETED",
            ));
        }
        let end = next_date(self.first_date, duration_days - 1)
            .map_err(|error| error.with_field("durationDays"))?;
        if end < today {
            return Err(DomainError::business_rule(
                "An active iteration must include today.",
                "ITERATION_END_IN_PAST",
            ));
        }
        if next_start.is_some_and(|start| end >= start) {
            return Err(DomainError::business_rule(
                "End before the next iteration starts.",
                "ITERATION_OVERLAP",
            ));
        }
        Ok(end)
    }
}

fn validate_duration(days: i32) -> DomainResult<()> {
    if !(1..=366).contains(&days) {
        return Err(
            DomainError::validation("Use a duration of 1 to 366 days.").with_field("durationDays")
        );
    }
    Ok(())
}

/// Opt-in continuation of a saved calendar. Dates are inclusive and UTC
/// determines today's civil date on the server.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct IterationSchedule {
    duration_days: i32,
    break_days: i32,
}

impl IterationSchedule {
    pub fn new(duration_days: i32, break_days: i32) -> DomainResult<Self> {
        validate_duration(duration_days)?;
        if !(0..=365).contains(&break_days) {
            return Err(
                DomainError::validation("Use a break of 0 to 365 days.").with_field("breakDays")
            );
        }
        Ok(Self {
            duration_days,
            break_days,
        })
    }

    pub fn duration_days(self) -> i32 {
        self.duration_days
    }
    pub fn break_days(self) -> i32 {
        self.break_days
    }

    /// Continue the saved cadence without fabricating completed cycles after
    /// downtime. An active cycle and the next cycle are the largest batch.
    pub fn upcoming(self, last_end: Date, today: Date) -> Option<IterationBatch> {
        let period = self.duration_days + self.break_days;
        let mut first_date = next_date(last_end, self.break_days + 1).ok()?;
        if today >= first_date {
            let elapsed = (today - first_date).get_days();
            let aligned = next_date(first_date, elapsed - elapsed % period).ok()?;
            first_date = if elapsed % period < self.duration_days {
                aligned
            } else {
                next_date(aligned, period).ok()?
            };
        }
        let end = next_date(first_date, self.duration_days - 1).ok()?;
        let another = first_date <= today && next_date(end, period).is_ok();
        Some(IterationBatch {
            first_date,
            duration_days: self.duration_days,
            break_days: self.break_days,
            count: if another { 2 } else { 1 },
        })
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
        IterationSchedule::new(self.duration_days, self.break_days)?;
        if !(1..=52).contains(&self.count) {
            return Err(
                DomainError::validation("Generate 1 to 52 iterations at a time.")
                    .with_field("count"),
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
                id: crate::clock::identifier(),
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

    pub fn schedule_revision(
        &self,
        edit: Edit,
        current: Option<IterationSchedule>,
        next: Option<IterationSchedule>,
        last: Option<&Iteration>,
    ) -> DomainResult<Record> {
        self.require_iterations()?;
        let revision = self.record().checked(edit, current != next)?;
        if let Some(schedule) = next {
            let tail = last.ok_or_else(|| {
                DomainError::business_rule(
                    "Append the first cycle before scheduling iterations.",
                    "EMPTY_CALENDAR",
                )
            })?;
            if current != next {
                next_date(tail.last_date, schedule.break_days + schedule.duration_days)?;
            }
        }
        Ok(revision)
    }

    pub fn update_iteration(
        &self,
        project: Record,
        edit: Edit,
        iteration: &mut Iteration,
        name: Option<&str>,
        duration_days: i32,
        next_start: Option<Date>,
    ) -> DomainResult<Record> {
        self.require_iterations()?;
        self.record().checked(edit, false)?;
        let name = name.map(Iteration::normalize_name).transpose()?;
        let resized = iteration.duration_days != duration_days;
        let last_date = if resized {
            iteration.resized_end(
                duration_days,
                Offset::UTC.to_datetime(edit.at).date(),
                next_start,
            )?
        } else {
            iteration.last_date
        };
        let changed = resized || iteration.name.as_deref() != name;
        let next = self.record().checked(edit, changed)?;
        if changed {
            project.related(edit)?;
            iteration.name = name.map(str::to_owned);
            iteration.duration_days = duration_days;
            iteration.last_date = last_date;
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
    fn resizing_respects_history_and_inclusive_dates() -> DomainResult<()> {
        let items = BATCH.generate(None)?;
        let cycle = &items[0];
        let next = Some(items[1].first_date);
        let today = date(2028, 2, 29);
        assert_eq!(cycle.resized_end(3, today, next)?, date(2028, 3, 1));
        assert_eq!(
            cycle.resized_end(1, cycle.first_date, next)?,
            cycle.first_date
        );
        assert_eq!(cycle.resized_end(366, today, None)?, date(2029, 2, 27));
        assert_eq!(
            cycle.resized_end(4, today, next).unwrap_err().code(),
            "ITERATION_OVERLAP"
        );
        assert_eq!(
            cycle.resized_end(1, today, next).unwrap_err().code(),
            "ITERATION_END_IN_PAST"
        );
        assert_eq!(
            cycle
                .resized_end(3, date(2028, 3, 1), next)
                .unwrap_err()
                .code(),
            "ITERATION_COMPLETED"
        );
        for days in [i32::MIN, 0, 367, i32::MAX] {
            assert!(cycle.resized_end(days, today, None).is_err());
        }
        let edge = IterationBatch {
            first_date: date(9999, 12, 31),
            duration_days: 1,
            count: 1,
            ..BATCH
        }
        .generate(None)?;
        assert!(edge[0].resized_end(2, today, None).is_err());
        Ok(())
    }

    #[test]
    fn schedule_respects_breaks_and_stops_at_the_calendar_limit() -> DomainResult<()> {
        let schedule = IterationSchedule::new(2, 1)?;
        let end = date(2024, 2, 26);
        for (day, first, count) in [
            (date(2024, 2, 25), date(2024, 2, 28), 1),
            (date(2024, 2, 29), date(2024, 2, 28), 2),
            (date(2024, 3, 1), date(2024, 3, 2), 1),
            (date(2024, 3, 5), date(2024, 3, 5), 2),
        ] {
            let batch = schedule.upcoming(end, day).unwrap();
            assert_eq!((batch.first_date, batch.count), (first, count));
        }
        let final_day = date(9999, 12, 31);
        assert!(schedule.upcoming(final_day, final_day).is_none());
        let last = schedule.upcoming(date(9999, 12, 28), final_day).unwrap();
        assert_eq!(last.count, 1);
        assert_eq!(last.generate(None)?[0].last_date, final_day);
        Ok(())
    }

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
