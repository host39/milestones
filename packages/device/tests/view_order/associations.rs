use jiff::Timestamp;
use milestones_core::{
    DomainResult, GoalPatch, LabelFields, LabelScope, Presentation, ProjectPatch, ViewChange,
    ViewPatch, WorkParent, WorkScope,
};
use uuid::Uuid;

use crate::common::TestResult;
use crate::{Plan, Store};

impl Store {
    async fn label(&self, scope: LabelScope, name: &str) -> DomainResult<Uuid> {
        let label = self
            .labels
            .create(
                self.owner,
                scope,
                None,
                Timestamp::UNIX_EPOCH,
                LabelFields {
                    name: name.into(),
                    ..LabelFields::default()
                },
            )
            .await?;
        Ok(label.id())
    }

    pub(super) async fn associations(&self) -> TestResult {
        let plan = self.plan().await?;
        self.table(plan).await?;
        let Plan { project, a, b, .. } = plan;
        let duplicate = "Café, MVP";
        let shared = self.label(LabelScope::Shared, duplicate).await?;
        let local = self.label(LabelScope::Project(project), duplicate).await?;
        let ops = self.label(LabelScope::Shared, "Ops").await?;
        let scope = |item_id| WorkScope {
            parent: WorkParent::Project(project),
            item_id,
        };
        for (id, label) in [(a, local), (a, shared), (b, ops)] {
            self.labels
                .assign(self.owner, scope(id), label, None, Timestamp::UNIX_EPOCH)
                .await?;
        }
        let link = self
            .labels
            .assign(self.owner, scope(b), local, None, Timestamp::UNIX_EPOCH)
            .await?;
        self.check_labels(plan).await?;
        self.labels
            .unassign(scope(b), self.edit(link.id(), 1))
            .await?;
        let query = r#"label:"Café, MVP""#;
        assert_eq!(self.filtered(plan, query, 100, 0).await?, (1, vec![a]));
        assert_eq!(
            self.siblings(WorkParent::Project(project), query, 0)
                .await?,
            (1, vec![a])
        );
        self.labels.delete(self.edit(local, 1)).await?;
        assert_eq!(self.filtered(plan, query, 100, 0).await?, (1, vec![a]));
        self.labels.delete(self.edit(shared, 1)).await?;
        assert_eq!(self.filtered(plan, query, 100, 0).await?, (0, vec![]));
        self.check_goals(plan).await
    }

    async fn check_labels(&self, plan: Plan) -> TestResult {
        let Plan { a, b, c, .. } = plan;
        for (query, ids) in [
            (r#"label:"Café, MVP""#, vec![a, b]),
            (r#"label:"Café, MVP" label:Ops"#, vec![b]),
            (r#"label:"Café, MVP",Ops"#, vec![a, b]),
            (r#"-label:"Café, MVP",Ops"#, vec![c]),
            (r#"label:"Cafe, MVP","café, MVP""#, vec![]),
            ("label:ops", vec![]),
            ("label:Ops -has:goal", vec![b]),
            ("has:label", vec![a, b]),
            ("no:label", vec![c]),
            ("-no:label", vec![a, b]),
            ("has:label,goal", vec![a, b]),
            ("no:label,goal", vec![a, c, b]),
            ("-label:Ops", vec![a, c]),
            (r#"label:"O'Brien""#, vec![]),
        ] {
            let (total, rows) = self.filtered(plan, query, 100, 0).await?;
            assert_eq!(total, ids.len() as u64, "{query}");
            assert_eq!(rows, ids, "{query}");
        }
        assert_eq!(self.filtered(plan, "has:label", 1, 1).await?, (2, vec![b]));
        let alternative = format!("{},", "x".repeat(134));
        let long = format!("label:{}Ops", alternative.repeat(15));
        assert_eq!(self.filtered(plan, &long, 1, 0).await?, (1, vec![b]));
        Ok(())
    }

    async fn check_goal_matches(&self, plan: Plan, query: &str) -> TestResult {
        let Plan { project, b, c, .. } = plan;
        assert_eq!(self.filtered(plan, query, 1, 1).await?, (3, vec![c]));
        assert_eq!(
            self.siblings(WorkParent::Project(project), query, 1)
                .await?,
            (3, vec![b])
        );
        assert_eq!(
            self.filtered(plan, r#"goal:"launch V1""#, 100, 0).await?,
            (0, vec![])
        );
        assert_eq!(
            self.filtered(plan, "has:goal label:Ops", 100, 0).await?,
            (1, vec![b])
        );
        Ok(())
    }

    async fn check_goals(&self, plan: Plan) -> TestResult {
        let Plan {
            project,
            board,
            a,
            b,
            c,
            ..
        } = plan;
        let query = r#"goal:Other,"Launch V1""#;
        assert_eq!(self.filtered(plan, "has:goal", 100, 0).await?, (0, vec![]));
        assert_eq!(
            self.filtered(plan, "-goal:Other", 100, 0).await?,
            (3, vec![a, c, b])
        );
        let goal = self
            .goals
            .create(
                self.owner,
                None,
                Timestamp::UNIX_EPOCH,
                "Launch V1",
                Presentation::default(),
                0,
            )
            .await?;
        self.projects
            .update(
                self.edit(project, 4),
                ProjectPatch {
                    goal_id: Some(Some(goal.id())),
                    ..ProjectPatch::default()
                },
            )
            .await?;
        self.check_goal_matches(plan, query).await?;
        self.views
            .change(
                project,
                self.edit(board, 1),
                ViewChange::update(ViewPatch {
                    filter: Some(query.into()),
                    ..ViewPatch::default()
                }),
            )
            .await?;
        assert_eq!(self.ordered(project, board, 2).await?, [a, b, c]);
        let renamed = self
            .goals
            .update(
                self.edit(goal.id(), goal.record().revision()),
                GoalPatch {
                    title: Some("Later".into()),
                    ..GoalPatch::default()
                },
            )
            .await?;
        assert!(self.ordered(project, board, 2).await?.is_empty());
        assert_eq!(self.filtered(plan, "no:goal", 100, 0).await?, (0, vec![]));
        self.goals
            .delete(self.edit(renamed.id(), renamed.record().revision()))
            .await?;
        assert_eq!(
            self.filtered(plan, "no:goal", 100, 0).await?,
            (3, vec![a, c, b])
        );
        Ok(())
    }
}
