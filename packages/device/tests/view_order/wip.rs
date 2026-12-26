use jiff::civil::date;
use milestones_core::{
    BoardSwimlane, ChangeRepository, ColumnLane, ColumnValue, DomainResult, TaskStatus, ViewChange,
    ViewFilter, ViewPatch, WipLane, WipLimit,
};
use uuid::Uuid;

use crate::{Plan, Store, done, movement};

impl Store {
    pub(crate) async fn wip_counts(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let lane = WipLane::Status(TaskStatus::Done);
        let limit = WipLimit { lane, max_items: 0 };
        let today = date(2028, 2, 29);
        let saved = || ViewFilter::Saved {
            today,
            account: Uuid::nil(),
        };
        let edit = self.edit(plan.board, 1);
        let first = self
            .views
            .replace_wip(plan.project, edit, vec![limit])
            .await?;
        assert_eq!(first, 2);
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, saved())
                .await?,
            (2, vec![(limit, 0)])
        );

        self.move_with_priority_swimlanes(plan, limit, saved())
            .await?;
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, saved())
                .await?,
            (4, vec![(limit, 1)])
        );
        let only_todo = ViewFilter::parse(Some("status:todo"), today, Uuid::nil())?;
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, only_todo)
                .await?,
            (4, vec![(limit, 0)])
        );
        let removed = self
            .views
            .replace_wip(plan.project, self.edit(plan.board, 4), vec![])
            .await?;
        assert_eq!(removed, 5);
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, saved())
                .await?,
            (5, vec![])
        );
        Ok(())
    }

    async fn move_with_priority_swimlanes(
        &self,
        plan: Plan,
        limit: WipLimit,
        filter: ViewFilter,
    ) -> DomainResult<()> {
        let project = self.projects.get(self.owner, plan.project).await?;
        let patch = ViewChange::update(ViewPatch {
            board_swimlane: Some(BoardSwimlane::Priority),
            ..ViewPatch::default()
        });
        let grouped = self
            .views
            .change(plan.project, self.edit(plan.board, 2), patch)
            .await?;
        assert_eq!(grouped.board_swimlane(), BoardSwimlane::Priority);
        assert_eq!(grouped.record().revision(), 3);
        assert_eq!(self.projects.get(self.owner, plan.project).await?, project);
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, filter)
                .await?,
            (3, vec![(limit, 0)])
        );

        let movement = done(plan.c, None);
        assert_eq!(
            self.views
                .move_task(plan.project, self.edit(plan.board, 2), movement)
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );
        let moved = self
            .views
            .move_task(plan.project, self.edit(plan.board, 3), movement)
            .await?;
        assert_eq!(moved.board_swimlane(), BoardSwimlane::Priority);
        assert_eq!(
            self.views.get(self.owner, plan.project, plan.board).await?,
            moved
        );
        Ok(())
    }

    pub(super) async fn iteration_limits(&self) -> DomainResult<()> {
        let (plan, field, field_revision, cycle) = self.iteration_board().await?;
        let (_, _, _, foreign) = self.iteration_board().await?;
        let column = |id| ColumnLane {
            field_id: field,
            field_revision,
            value: Some(ColumnValue::Iteration(id)),
        };
        let limit = |id| WipLimit {
            lane: WipLane::Iteration(id),
            max_items: 0,
        };
        let empty = WipLimit {
            lane: WipLane::Unassigned,
            max_items: 2,
        };
        let edit = self.edit(plan.board, 2);
        let target = movement(plan.b, None, None);
        let cursor = self.changes.cursor(self.owner).await?;
        for invalid in [foreign, Uuid::now_v7()] {
            assert_eq!(
                self.views
                    .replace_wip(plan.project, edit, vec![empty, limit(invalid)])
                    .await
                    .unwrap_err()
                    .code(),
                "ENTITY_NOT_FOUND"
            );
            assert_eq!(
                self.views
                    .move_column(plan.project, edit, target, column(invalid))
                    .await
                    .unwrap_err()
                    .code(),
                "ENTITY_NOT_FOUND"
            );
        }
        self.check_iteration_rollback(plan, field, cursor).await?;

        self.views
            .replace_wip(plan.project, edit, vec![empty, limit(cycle)])
            .await?;
        let status = || {
            self.views.wip_status(
                self.owner,
                plan.project,
                plan.board,
                ViewFilter::Saved {
                    today: date(2028, 2, 29),
                    account: Uuid::nil(),
                },
            )
        };
        assert_eq!(status().await?, (3, vec![(limit(cycle), 0), (empty, 3)]));
        assert_eq!(
            self.views
                .move_column(plan.project, edit, target, column(cycle))
                .await
                .unwrap_err()
                .code(),
            "STALE_REVISION"
        );

        // A zero limit warns but never blocks. Resizing the cycle preserves membership.
        self.views
            .move_column(
                plan.project,
                self.edit(plan.board, 3),
                target,
                column(cycle),
            )
            .await?;
        self.fields
            .update_iteration(
                plan.project,
                self.edit(field, field_revision),
                cycle,
                Some("Review"),
                2,
            )
            .await?;
        assert_eq!(status().await?, (4, vec![(limit(cycle), 1), (empty, 2)]));
        let next = ViewFilter::parse(Some("iteration:@next"), date(2028, 2, 29), Uuid::nil())?;
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, next)
                .await?,
            (4, vec![(limit(cycle), 0), (empty, 0)])
        );
        Ok(())
    }

    async fn check_iteration_rollback(
        &self,
        plan: Plan,
        field: Uuid,
        cursor: i64,
    ) -> DomainResult<()> {
        assert_eq!(self.changes.cursor(self.owner).await?, cursor);
        assert_eq!(
            self.ordered(plan.project, plan.board, 2).await?,
            [plan.a, plan.b, plan.c]
        );
        assert_eq!(
            self.fields
                .value(self.owner, plan.project, plan.b, field)
                .await?,
            (1, None)
        );
        Ok(())
    }
}
