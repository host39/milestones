use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::{DomainError, DomainResult};

/// A goal's Markdown description or a project's short description and visual identity.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Presentation {
    pub description: String,
    pub icon: String,
    /// Red, green and blue channels, or the client's default when unset.
    pub color: Option<[u8; 3]>,
}

/// Inclusive calendar dates, restricted to years 0001–9999 across both stores.
/// Either date may be unknown.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Schedule {
    start: Option<Date>,
    end: Option<Date>,
}

impl Schedule {
    pub fn new(start: Option<Date>, end: Option<Date>) -> DomainResult<Self> {
        for (field, date) in [("start", start), ("end", end)] {
            if date.is_some_and(|date| !(1..=9999).contains(&date.year())) {
                return Err(
                    DomainError::validation("Enter a year between 0001 and 9999.")
                        .with_field(field),
                );
            }
        }
        if let (Some(start), Some(end)) = (start, end)
            && start > end
        {
            return Err(
                DomainError::validation("The start date cannot be after the end date.")
                    .with_field("start"),
            );
        }
        Ok(Self { start, end })
    }

    pub fn start(self) -> Option<Date> {
        self.start
    }

    pub fn end(self) -> Option<Date> {
        self.end
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Priority {
    Low,
    #[default]
    Medium,
    High,
    Urgent,
}

/// Estimates are points, independent of the time spent on the work.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Estimate(f64);

impl Estimate {
    pub fn new(points: f64) -> DomainResult<Self> {
        if !(0.0..=100_000.0).contains(&points) {
            return Err(
                DomainError::validation("Enter an estimate between 0 and 100,000 points.")
                    .with_field("estimate"),
            );
        }
        Ok(Self(points))
    }

    pub fn points(self) -> f64 {
        self.0
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct TaskDetails {
    pub description: String,
    pub priority: Priority,
    /// The end of a task's schedule is its due date.
    pub schedule: Schedule,
    pub estimate: Option<Estimate>,
    pub tracked_minutes: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    use jiff::civil::date;

    #[test]
    fn schedules_allow_unscheduled_partial_and_single_day_work() -> DomainResult<()> {
        let leap_day = date(2028, 2, 29);
        let next = date(2028, 3, 1);
        for (start, end) in [
            (None, None),
            (Some(leap_day), None),
            (None, Some(next)),
            (Some(leap_day), Some(leap_day)),
            (Some(leap_day), Some(next)),
        ] {
            let schedule = Schedule::new(start, end)?;
            assert_eq!((schedule.start(), schedule.end()), (start, end));
        }
        assert!(Date::new(2027, 2, 29).is_err());
        assert!(Schedule::new(Some(next), Some(leap_day)).is_err());
        Ok(())
    }

    #[test]
    fn schedule_dates_fit_both_storage_formats() -> DomainResult<()> {
        Schedule::new(Some(date(1, 1, 1)), Some(date(9999, 12, 31)))?;
        assert!(Schedule::new(Some(date(0, 1, 1)), None).is_err());
        assert!(Schedule::new(None, Some(date(-1, 12, 31))).is_err());
        Ok(())
    }

    #[test]
    fn estimates_accept_fractional_points_within_the_editor_range() -> DomainResult<()> {
        for points in [0.0, 0.5, 100_000.0] {
            assert_eq!(Estimate::new(points)?.points(), points);
        }
        for points in [-0.5, 100_000.5, f64::NAN, f64::INFINITY] {
            assert!(Estimate::new(points).is_err());
        }
        Ok(())
    }
}
