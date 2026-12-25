use jiff::civil::Date;
use uuid::Uuid;

use crate::{
    DomainError, DomainResult, Edit, FieldOption, PaginatedResult, ProjectHeader, ProjectView,
    Record, Schedule, TaskStatus, ViewLayout, WorkHeader,
};

/// A task paired with its live column in the Board's selected field.
#[derive(Debug)]
pub struct BoardTask {
    pub task: WorkHeader,
    pub column_id: Option<Uuid>,
}

#[derive(Debug)]
pub enum BoardSource {
    SingleSelect(Vec<FieldOption>),
    Iteration,
}

/// Column source and one ordered page of assignments from the same view snapshot.
#[derive(Debug)]
pub struct BoardTasks {
    pub field_id: Uuid,
    pub field_revision: i64,
    pub source: BoardSource,
    pub page: PaginatedResult<BoardTask>,
}

/// A saved Roadmap's effective dates alongside the unchanged task.
#[derive(Clone, Debug, PartialEq)]
pub struct RoadmapTask {
    pub task: WorkHeader,
    pub start: Option<Date>,
    pub end: Option<Date>,
}

/// Both endpoints come from the locked Roadmap, never from caller-supplied field IDs.
#[derive(Clone, Copy, Debug)]
pub struct RoadmapEdit {
    pub task_id: Uuid,
    pub task_revision: i64,
    pub start: Option<Date>,
    pub end: Option<Date>,
}

impl RoadmapEdit {
    pub fn task_edit(self, edit: Edit) -> Edit {
        Edit {
            id: self.task_id,
            expected_revision: self.task_revision,
            ..edit
        }
    }

    /// Validate the visible range and return the resulting ordinary task schedule.
    pub fn resolve(
        self,
        project: &ProjectHeader,
        view: &ProjectView,
        edit: Edit,
        task: &WorkHeader,
    ) -> DomainResult<Schedule> {
        if project.id() != view.project_id() {
            return Err(DomainError::not_found("View", edit.id.to_string()));
        }
        project.require_view_edit(edit.owner)?;
        view.record().checked(edit, false)?;
        let task_edit = self.task_edit(edit);
        task.record().checked(task_edit, false)?;
        if view.layout() != ViewLayout::Roadmap {
            return Err(DomainError::business_rule(
                "Choose a Roadmap to edit dates.",
                "ROADMAP_REQUIRED",
            ));
        }
        Schedule::new(self.start, self.end)?;
        let start = view.roadmap_start_field_id();
        let end = view.roadmap_end_field_id();
        if start.is_some() && start == end && self.start != self.end {
            return Err(DomainError::validation(
                "Use the same date for both ends of a single date field.",
            )
            .with_field("end"));
        }
        let current = task.fields().details.schedule;
        let next = Schedule::new(
            if start.is_some() {
                current.start()
            } else {
                self.start
            },
            if end.is_some() {
                current.end()
            } else {
                self.end
            },
        )?;
        task.record().checked(task_edit, current != next)?;
        Ok(next)
    }
}

const GAP: i64 = 1 << 20;

#[derive(Clone, Copy, Debug)]
pub struct ColumnLane {
    pub field_id: Uuid,
    pub field_revision: i64,
    pub value: Option<ColumnValue>,
}

#[derive(Clone, Copy, Debug)]
pub enum ColumnValue {
    Option(Uuid),
    Iteration(Uuid),
}

#[derive(Clone, Copy, Debug)]
pub struct TaskMove {
    pub task_id: Uuid,
    pub task_revision: i64,
    pub previous_id: Option<Uuid>,
    pub next_id: Option<Uuid>,
    pub status: Option<TaskStatus>,
}

/// One-based positions in the locked destination. A cross-lane move has no current position.
#[derive(Clone, Copy, Debug, Default)]
pub struct TaskPositions {
    pub peers: i64,
    pub current: Option<i64>,
    pub previous: Option<i64>,
    pub next: Option<i64>,
    pub previous_rank: Option<i64>,
    pub next_rank: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Placement {
    pub rank: i64,
    /// If present, re-space existing destination rows by this step before insertion.
    pub spacing: Option<i64>,
}

fn stale() -> DomainError {
    DomainError::business_rule(
        "The destination has changed. Reload before moving the task.",
        "STALE_REVISION",
    )
}

fn limit() -> DomainError {
    DomainError::business_rule("The task order limit was reached.", "TASK_ORDER_LIMIT")
}

impl TaskMove {
    pub fn validate(&self) -> DomainResult<()> {
        if self.task_revision <= 0 {
            return Err(DomainError::validation("Enter a positive task revision.")
                .with_field("taskRevision"));
        }
        if self.previous_id == Some(self.task_id)
            || self.next_id == Some(self.task_id)
            || (self.previous_id.is_some() && self.previous_id == self.next_id)
        {
            return Err(DomainError::validation(
                "Choose distinct neighboring tasks.",
            ));
        }
        Ok(())
    }

    pub fn task_edit(self, edit: Edit) -> Edit {
        Edit {
            id: self.task_id,
            expected_revision: self.task_revision,
            ..edit
        }
    }

    fn validate_destination(
        self,
        project: &ProjectHeader,
        view: &ProjectView,
        edit: Edit,
        task: Record,
    ) -> DomainResult<()> {
        self.validate()?;
        if project.id() != view.project_id() {
            return Err(DomainError::not_found("View", edit.id.to_string()));
        }
        project.require_view_edit(edit.owner)?;
        view.record().checked(edit, false)?;
        task.checked(self.task_edit(edit), false)?;
        if !view.sort().is_manual() && view.layout() != ViewLayout::Roadmap {
            return Err(DomainError::business_rule(
                "Switch to manual order before moving tasks.",
                "VIEW_SORTED",
            ));
        }
        Ok(())
    }

    pub fn column_destination(
        self,
        project: &ProjectHeader,
        view: &ProjectView,
        edit: Edit,
        task: Record,
        lane: ColumnLane,
    ) -> DomainResult<()> {
        self.validate_destination(project, view, edit, task)?;
        if self.status.is_some() {
            return Err(
                DomainError::validation("Custom column moves do not set Status.")
                    .with_field("status"),
            );
        }
        if view.board_column_field_id() != Some(lane.field_id) {
            return Err(stale());
        }
        Ok(())
    }

    pub fn destination(
        self,
        project: &ProjectHeader,
        view: &ProjectView,
        edit: Edit,
        task: Record,
        status: TaskStatus,
    ) -> DomainResult<Option<TaskStatus>> {
        self.validate_destination(project, view, edit, task)?;
        match view.layout() {
            ViewLayout::Table if self.status.is_none() => Ok(None),
            ViewLayout::Table => {
                Err(DomainError::validation("Only a Board move can set status.")
                    .with_field("status"))
            }
            ViewLayout::Board if view.board_column_field_id().is_some() => {
                Err(DomainError::business_rule(
                    "Status-based moves are unavailable for this Board's column field.",
                    "VIEW_CUSTOM_COLUMNS",
                ))
            }
            ViewLayout::Board => {
                let next = self.status.unwrap_or(status);
                if next != status {
                    task.checked(self.task_edit(edit), true)?;
                }
                Ok(Some(next))
            }
            ViewLayout::Roadmap => Err(DomainError::business_rule(
                "Move tasks in Table or Board views.",
                "VIEW_LAYOUT",
            )),
        }
    }

    /// Check the requested gap after removing the moving row. Missing supplied
    /// anchors are stale, including when they left this lane through another view.
    pub fn placement(self, positions: TaskPositions) -> DomainResult<Option<Placement>> {
        let position = |slot: i64| {
            if positions.current.is_some_and(|current| current < slot) {
                slot - 1
            } else {
                slot
            }
        };
        let previous = match self.previous_id {
            Some(_) => position(positions.previous.ok_or_else(stale)?),
            None => 0,
        };
        let next = match self.next_id {
            Some(_) => position(positions.next.ok_or_else(stale)?),
            None => positions.peers.checked_add(1).ok_or_else(limit)?,
        };
        if previous.checked_add(1) != Some(next) {
            return Err(stale());
        }
        if positions.current == Some(next) {
            return Ok(None);
        }
        let rank = match (positions.previous_rank, positions.next_rank) {
            (None, _) if self.previous_id.is_some() => None,
            (None, None) => Some(0),
            (None, Some(right)) => right.checked_sub(GAP),
            (Some(left), None) => left.checked_add(GAP),
            (Some(left), Some(right)) => {
                let middle = left.midpoint(right);
                (left < middle && middle < right).then_some(middle)
            }
        };
        if let Some(rank) = rank {
            return Ok(Some(Placement {
                rank,
                spacing: None,
            }));
        }
        // Missing predecessor rank, exhausted gap or signed boundary. Re-space
        // only this destination, then use the midpoint of the requested gap.
        if positions.peers >= i64::MAX / GAP {
            return Err(limit());
        }
        let rank = previous
            .checked_mul(GAP)
            .and_then(|left| left.checked_add(GAP / 2))
            .ok_or_else(limit)?;
        Ok(Some(Placement {
            rank,
            spacing: Some(GAP),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movement() -> TaskMove {
        TaskMove {
            task_id: crate::clock::identifier(),
            task_revision: 1,
            previous_id: Some(crate::clock::identifier()),
            next_id: Some(crate::clock::identifier()),
            status: None,
        }
    }

    fn positions(left: i64, right: i64) -> TaskPositions {
        TaskPositions {
            peers: 2,
            current: None,
            previous: Some(1),
            next: Some(2),
            previous_rank: Some(left),
            next_rank: Some(right),
        }
    }

    #[test]
    fn signed_ranks_handle_ties_exhaustion_and_boundaries() -> DomainResult<()> {
        let movement = movement();
        let signed = movement
            .placement(positions(i64::MIN, i64::MAX))?
            .expect("gap");
        assert!(signed.spacing.is_none());
        assert!(signed.rank.abs() <= 1);
        for (left, right) in [(1, 1), (-1, 0), (i64::MAX - 1, i64::MAX)] {
            let plan = movement.placement(positions(left, right))?.expect("gap");
            assert_eq!(plan.spacing, Some(GAP));
            assert_eq!(plan.rank, GAP + GAP / 2);
        }
        let head = TaskMove {
            previous_id: None,
            ..movement
        };
        let first = TaskPositions {
            peers: 1,
            next: Some(1),
            next_rank: Some(i64::MIN),
            ..TaskPositions::default()
        };
        assert_eq!(head.placement(first)?.expect("head").spacing, Some(GAP));
        let tail = TaskMove {
            next_id: None,
            ..movement
        };
        let last = TaskPositions {
            peers: 1,
            previous: Some(1),
            previous_rank: Some(i64::MAX),
            ..TaskPositions::default()
        };
        assert_eq!(tail.placement(last)?.expect("tail").spacing, Some(GAP));
        Ok(())
    }

    #[test]
    fn stale_and_duplicate_neighbors_are_rejected_before_planning() -> DomainResult<()> {
        let movement = movement();
        let mut current = positions(1, 2);
        current.current = Some(2);
        current.next = Some(3);
        assert_eq!(movement.placement(current)?, None);
        current.peers = 3;
        current.next = Some(4);
        assert_eq!(
            movement.placement(current).unwrap_err().code(),
            "STALE_REVISION"
        );
        current.next = None;
        assert_eq!(
            movement.placement(current).unwrap_err().code(),
            "STALE_REVISION"
        );
        for next_id in [movement.previous_id, Some(movement.task_id)] {
            assert!(
                TaskMove {
                    next_id,
                    ..movement
                }
                .validate()
                .is_err()
            );
        }
        Ok(())
    }
}
