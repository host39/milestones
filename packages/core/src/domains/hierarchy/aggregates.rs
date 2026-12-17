use uuid::Uuid;

use crate::{Priority, TaskStatus};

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
