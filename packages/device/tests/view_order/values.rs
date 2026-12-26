use jiff::civil::date;
use milestones_core::{
    DomainResult, FieldChange, FieldType, FieldValue, IterationBatch, NewField, OptionInput,
    PaginationOptions, ProjectView, ViewChange, ViewFilter, ViewLayout, ViewPatch, WorkFields,
    WorkParent,
};
use uuid::Uuid;

use crate::{Plan, Store, movement};

fn visible(ids: &[Uuid]) -> ViewChange {
    ViewChange::update(ViewPatch {
        visible_field_ids: Some(ids.to_vec()),
        ..ViewPatch::default()
    })
}

fn saved() -> ViewFilter {
    ViewFilter::Saved {
        today: date(2028, 2, 29),
        account: Uuid::nil(),
    }
}

impl Store {
    async fn display_field(&self, project: Uuid, field_type: FieldType) -> DomainResult<Uuid> {
        let revision = self
            .projects
            .get(self.owner, project)
            .await?
            .record()
            .revision();
        let field = self
            .fields
            .create(
                self.edit(project, revision),
                NewField {
                    title: format!("{field_type:?}"),
                    order: None,
                    field_type,
                    unit: (field_type == FieldType::Number).then(|| "pts".into()),
                },
            )
            .await?;
        Ok(field.id())
    }

    async fn display_fixture(&self, plan: Plan) -> DomainResult<[Uuid; 5]> {
        let project = plan.project;
        let text = self.display_field(project, FieldType::Text).await?;
        let number = self.display_field(project, FieldType::Number).await?;
        let day = self.display_field(project, FieldType::Date).await?;
        let choice = self.display_field(project, FieldType::SingleSelect).await?;
        let cycle = self.display_field(project, FieldType::Iteration).await?;
        let (_, options) = self
            .fields
            .replace_options(
                project,
                self.edit(choice, 1),
                vec![OptionInput {
                    id: None,
                    name: "Next".into(),
                    color: [0, 0, 0],
                    description: String::new(),
                }],
            )
            .await?;
        let (_, calendar) = self
            .fields
            .append_iterations(
                project,
                self.edit(cycle, 1),
                IterationBatch {
                    first_date: date(2028, 2, 29),
                    duration_days: 1,
                    count: 1,
                    break_days: 0,
                },
            )
            .await?;
        let mut revision = 1;
        for (id, field_revision, value) in [
            (text, 1, FieldValue::Text("🚀".repeat(4096))),
            (number, 1, FieldValue::Number(0.0)),
            (day, 1, FieldValue::Date(date(2028, 2, 29))),
            (choice, 2, FieldValue::SingleSelect(options[0].id)),
            (cycle, 2, FieldValue::Iteration(calendar[0].id)),
        ] {
            revision = self
                .fields
                .set_value(
                    project,
                    id,
                    field_revision,
                    self.edit(plan.a, revision),
                    Some(&value),
                )
                .await?;
        }
        Ok([text, number, day, choice, cycle])
    }

    pub(super) async fn display_values(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let deleted = self.add(plan.project, 4, 40).await?;
        self.work
            .delete(WorkParent::Project(plan.project), self.edit(deleted, 1))
            .await?;
        let child = self
            .work
            .create(
                WorkParent::Task {
                    project_id: plan.project,
                    task_id: plan.b,
                },
                self.edit(plan.b, 1),
                None,
                WorkFields {
                    title: "Hidden leaf".into(),
                    ..WorkFields::default()
                },
            )
            .await?;
        let fields = self.display_fixture(plan).await?;
        let neighbor = self.plan().await?;
        let selected = self.display_table(plan, fields, neighbor.project).await?;
        self.check_values(plan, fields, [neighbor.a, deleted, child.id()])
            .await?;
        let moved = self
            .views
            .move_task(
                plan.project,
                self.edit(plan.table, 2),
                movement(plan.c, None, Some(plan.a)),
            )
            .await?;
        assert_eq!(moved.visible_field_ids(), selected.visible_field_ids());
        self.display_board(plan, fields[0], fields[3]).await?;
        self.remove_display_field(plan, fields[0]).await
    }

    async fn display_table(
        &self,
        plan: Plan,
        fields: [Uuid; 5],
        neighbor: Uuid,
    ) -> DomainResult<ProjectView> {
        let selected = self
            .views
            .change(plan.project, self.edit(plan.table, 1), visible(&fields))
            .await?;
        let listed = self
            .views
            .list(self.owner, plan.project, PaginationOptions::default())
            .await?;
        assert_eq!(listed.items[0], selected);
        assert!(listed.items[1].visible_field_ids().is_empty());
        let foreign = self.display_field(neighbor, FieldType::Text).await?;
        let rejected = self
            .views
            .change(
                plan.project,
                self.edit(plan.table, 2),
                visible(&[fields[1], foreign]),
            )
            .await;
        assert_eq!(rejected.unwrap_err().code(), "VALIDATION_ERROR");
        assert_eq!(
            self.views.get(self.owner, plan.project, plan.table).await?,
            selected
        );
        Ok(selected)
    }

    async fn check_values(
        &self,
        plan: Plan,
        fields: [Uuid; 5],
        excluded: [Uuid; 3],
    ) -> DomainResult<()> {
        let tasks = [plan.a, plan.b, excluded[0], excluded[1], excluded[2]];
        let read = |owner| async move {
            self.views
                .field_values(owner, plan.project, plan.table, saved(), &tasks)
                .await
        };
        assert!(read(self.other).await.is_err());
        let (revision, page) = read(self.owner).await?;
        assert_eq!(revision, 2);
        assert_eq!(page.board_field_revision, None);
        assert_eq!(page.items.len(), 2);
        assert!(
            page.items
                .iter()
                .all(|row| !excluded.contains(&row.task_id))
        );
        assert_eq!(
            page.fields
                .iter()
                .map(|field| field.id())
                .collect::<Vec<_>>(),
            fields
        );
        assert_eq!(page.fields[1].unit(), Some("pts"));
        let row = page.items.iter().find(|row| row.task_id == plan.a).unwrap();
        assert_eq!(row.task_revision, 6);
        assert_eq!(
            row.values,
            [
                Some(format!("{}…", "🚀".repeat(160))),
                Some("0".into()),
                Some("2028-02-29".into()),
                Some("Next".into()),
                Some("Iteration 1".into()),
            ]
        );
        assert!(
            page.items
                .iter()
                .find(|row| row.task_id == plan.b)
                .unwrap()
                .values
                .iter()
                .all(Option::is_none)
        );
        Ok(())
    }

    async fn remove_display_field(&self, plan: Plan, field: Uuid) -> DomainResult<()> {
        self.views
            .change(plan.project, self.edit(plan.table, 3), ViewChange::Delete)
            .await?;
        let remove = || {
            self.fields.change(
                plan.project,
                self.edit(field, 1),
                FieldChange::Delete { task_count: 1 },
            )
        };
        assert_eq!(remove().await.unwrap_err().code(), "FIELD_IN_USE");
        self.views
            .change(
                plan.project,
                self.edit(plan.board, 2),
                ViewChange::update(ViewPatch {
                    layout: Some(ViewLayout::Roadmap),
                    ..ViewPatch::default()
                }),
            )
            .await?;
        remove().await?;
        assert!(
            self.views
                .change(
                    plan.project,
                    self.edit(plan.roadmap, 1),
                    ViewChange::update(ViewPatch {
                        layout: Some(ViewLayout::Table),
                        visible_field_ids: Some(vec![field]),
                        ..ViewPatch::default()
                    })
                )
                .await
                .is_err()
        );
        Ok(())
    }

    pub(super) async fn visibility_race(&self) -> DomainResult<()> {
        let plan = self.plan().await?;
        let id = self.display_field(plan.project, FieldType::Text).await?;
        let (select, remove) = tokio::join!(
            self.views
                .change(plan.project, self.edit(plan.table, 1), visible(&[id])),
            self.fields.change(
                plan.project,
                self.edit(id, 1),
                FieldChange::Delete { task_count: 0 }
            )
        );
        let view = self.views.get(self.owner, plan.project, plan.table).await?;
        match (select, remove) {
            (Ok(_), Err(error)) => {
                assert_eq!(error.code(), "FIELD_IN_USE");
                assert_eq!(view.visible_field_ids(), [id]);
            }
            (Err(error), Ok(_)) => {
                assert_eq!(error.code(), "VALIDATION_ERROR");
                assert!(view.visible_field_ids().is_empty());
                assert_eq!(view.record().revision(), 1);
            }
            result => panic!("expected one successful update, got {result:?}"),
        }
        Ok(())
    }

    async fn display_board(&self, plan: Plan, text: Uuid, source: Uuid) -> DomainResult<()> {
        self.views
            .change(
                plan.project,
                self.edit(plan.board, 1),
                ViewChange::update(ViewPatch {
                    filter: Some("is:done".into()),
                    board_column_field_id: Some(Some(source)),
                    visible_field_ids: Some(vec![text]),
                    ..ViewPatch::default()
                }),
            )
            .await?;
        let (_, filtered) = self
            .views
            .field_values(self.owner, plan.project, plan.board, saved(), &[plan.a])
            .await?;
        assert!(filtered.items.is_empty());
        let clear = ViewFilter::parse(Some(""), date(2028, 2, 29), Uuid::nil())?;
        let (_, page) = self
            .views
            .field_values(self.owner, plan.project, plan.board, clear, &[plan.a])
            .await?;
        assert_eq!(page.board_field_revision, Some(2));
        assert_eq!(page.fields.len(), 1);
        assert_eq!(page.fields[0].id(), text);
        assert_eq!(page.items[0].values.len(), 1);
        Ok(())
    }
}
