use jiff::civil::date;
use milestones_core::{DomainResult, TaskStatus, ViewFilter, WipLane, WipLimit};

use crate::{Store, done};

impl Store {
    pub(crate) async fn wip_counts(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let lane = WipLane::Status(TaskStatus::Done);
        let limit = WipLimit { lane, max_items: 0 };
        let today = date(2028, 2, 29);
        let saved = || ViewFilter::Saved(today);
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

        self.views
            .move_task(plan.project, self.edit(plan.board, 2), done(plan.c, None))
            .await?;
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, saved())
                .await?,
            (3, vec![(limit, 1)])
        );
        let only_todo = ViewFilter::parse(Some("status:todo"), today)?;
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, only_todo)
                .await?,
            (3, vec![(limit, 0)])
        );
        let removed = self
            .views
            .replace_wip(plan.project, self.edit(plan.board, 3), vec![])
            .await?;
        assert_eq!(removed, 4);
        assert_eq!(
            self.views
                .wip_status(self.owner, plan.project, plan.board, saved())
                .await?,
            (4, vec![])
        );
        Ok(())
    }
}
