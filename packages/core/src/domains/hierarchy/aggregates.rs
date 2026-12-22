use uuid::Uuid;

use crate::{DomainError, DomainResult, Priority, TaskStatus};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateField {
    Estimate,
    Number(Uuid),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateBy {
    Status,
    Priority,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum AggregateGroup {
    Status(TaskStatus),
    Priority(Priority),
}

#[derive(Debug, Default, PartialEq)]
pub struct NumberStats {
    pub task_count: u64,
    pub value_count: u64,
    pub sum: f64,
    pub average: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, PartialEq)]
pub struct ViewAggregates {
    pub overall: NumberStats,
    pub groups: Vec<(AggregateGroup, NumberStats)>,
}

fn range_error() -> DomainError {
    DomainError::business_rule(
        "The selected values exceed the supported numeric range.",
        "AGGREGATE_OUT_OF_RANGE",
    )
}

/// Adds the values of a view's tasks. Supply them in the order of the task IDs, so every store
/// gets the same sum.
#[derive(Default)]
pub struct NumberSum {
    stats: NumberStats,
    correction: f64,
}

impl NumberSum {
    pub fn add(&mut self, value: Option<f64>) -> DomainResult<()> {
        let stats = &mut self.stats;
        if stats.task_count == (1 << 53) - 1 {
            return Err(range_error());
        }
        stats.task_count += 1;
        let Some(value) = value else { return Ok(()) };
        // Neumaier summation preserves small terms when large terms cancel.
        // Reject intermediate overflow instead of serializing a nonfinite value.
        let sum = stats.sum + value;
        if !sum.is_finite() {
            return Err(range_error());
        }
        self.correction += if stats.sum.abs() >= value.abs() {
            (stats.sum - sum) + value
        } else {
            (value - sum) + stats.sum
        };
        stats.sum = sum;
        stats.value_count += 1;
        stats.min = Some(stats.min.map_or(value, |v| v.min(value)));
        stats.max = Some(stats.max.map_or(value, |v| v.max(value)));
        Ok(())
    }

    pub fn task_count(&self) -> u64 {
        self.stats.task_count
    }

    pub fn finish(self) -> DomainResult<NumberStats> {
        let mut stats = self.stats;
        stats.sum += self.correction;
        if !stats.sum.is_finite() {
            return Err(range_error());
        }
        if stats.value_count > 0 {
            stats.average = Some(stats.sum / stats.value_count as f64);
        }
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_preserves_cancellation_and_rejects_overflow() -> DomainResult<()> {
        let mut stats = NumberSum::default();
        for n in [1e16, 1.0, -1e16] {
            stats.add(Some(n))?;
        }
        assert_eq!(stats.finish()?.sum, 1.0);
        let mut stats = NumberSum::default();
        stats.add(Some(f64::MAX))?;
        assert_eq!(
            stats.add(Some(f64::MAX)).unwrap_err().code(),
            "AGGREGATE_OUT_OF_RANGE"
        );
        let mut stats = NumberSum::default();
        stats.add(None)?;
        assert_eq!(
            stats.finish()?,
            NumberStats {
                task_count: 1,
                ..NumberStats::default()
            }
        );
        Ok(())
    }
}
